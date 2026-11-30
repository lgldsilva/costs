import Foundation
import Testing
@testable import CostsPreview

private enum RetryPosterError: Error { case failed }

@MainActor
private final class RejectingPoster: NotificationPosting {
    private(set) var attempts = 0
    private(set) var acceptedPosts: [String] = []

    func requestAuthorization() async -> Bool { true }
    func settingsAuthorized() async -> Bool { true }

    func post(id: String, title: String, body: String) async throws {
        attempts += 1
        guard attempts > 1 else { throw RetryPosterError.failed }
        acceptedPosts.append(id)
    }
}

@MainActor
private final class RevokingPoster: NotificationPosting {
    private(set) var attempts = 0
    var authorized = true

    func requestAuthorization() async -> Bool { true }
    func settingsAuthorized() async -> Bool { authorized }

    func post(id: String, title: String, body: String) async throws {
        attempts += 1
        throw RetryPosterError.failed
    }
}

@MainActor
private final class FailsOncePoster: NotificationPosting {
    private(set) var attempts = 0
    private(set) var acceptedPosts: [String] = []

    func requestAuthorization() async -> Bool { true }
    func settingsAuthorized() async -> Bool { true }

    func post(id: String, title: String, body: String) async throws {
        attempts += 1
        if attempts == 2 { throw RetryPosterError.failed }
        acceptedPosts.append(id)
    }
}

private enum RetryTestError: Error { case cancelled }

@Suite("Retry de notificações")
struct NotifierRetryTests {
    @Test @MainActor func failureOnSecondEventCommitsOnlyAfterRetry() async throws {
        let root = FileManager.default.temporaryDirectory
            .appending(path: "costs-notifier-partial-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        let stateURL = root.appending(path: "state.json")
        let poster = FailsOncePoster()
        let notifier = QuotaNotifier(poster: poster, stateURL: stateURL, retryDelay: .milliseconds(60))
        let broken = try snapshot(#"{"providers":[{"id":"claude","ok":false,"error":"nocred","windows":[]},{"id":"codex","ok":false,"error":"auth","windows":[]},{"id":"xai","ok":false,"error":"expired","windows":[]}]}"#)

        notifier.evaluate(broken)
        for _ in 0..<50 where poster.attempts == 0 { try await Task.sleep(for: .milliseconds(5)) }
        try await Task.sleep(for: .milliseconds(20))
        #expect(poster.attempts == 2)
        #expect(poster.acceptedPosts == ["costs-credentials-claude"])
        #expect(NotifierStateStore.load(from: stateURL).credentialsBad.isEmpty)

        for _ in 0..<100 where poster.attempts < 5 { try await Task.sleep(for: .milliseconds(5)) }
        // O 1º evento já entregue se repete no retry; o commit só vem depois dos três.
        #expect(poster.acceptedPosts == ["costs-credentials-claude", "costs-credentials-claude",
                                         "costs-credentials-codex", "costs-credentials-xai"])
        #expect(NotifierStateStore.load(from: stateURL).credentialsBad
            == ["claude": true, "codex": true, "xai": true])
    }

    @Test @MainActor func cancelledRetryKeepsSnapshotAndNextEvaluateResumes() async throws {
        let root = FileManager.default.temporaryDirectory
            .appending(path: "costs-notifier-cancel-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        let stateURL = root.appending(path: "state.json")
        let poster = RejectingPoster()
        var cancels = true
        let notifier = QuotaNotifier(poster: poster, stateURL: stateURL,
                                     pause: { _ in if cancels { throw RetryTestError.cancelled } })
        let broken = try snapshot(#"{"providers":[{"id":"codex","ok":false,"error":"auth","windows":[]}]}"#)

        notifier.evaluate(broken)
        for _ in 0..<50 where poster.attempts == 0 { try await Task.sleep(for: .milliseconds(5)) }
        try await Task.sleep(for: .milliseconds(20))
        #expect(poster.attempts == 1)
        #expect(notifier.isDraining == false)
        #expect(notifier.pendingCount == 1)
        #expect(NotifierStateStore.load(from: stateURL).credentialsBad.isEmpty)

        // Sem o cancelamento, a mesma fila drena e commits.
        cancels = false
        notifier.evaluate(broken)
        for _ in 0..<100 where poster.attempts < 2 { try await Task.sleep(for: .milliseconds(5)) }
        #expect(poster.attempts == 2)
        #expect(notifier.pendingCount == 0)
        #expect(NotifierStateStore.load(from: stateURL).credentialsBad["codex"] == true)
    }

    @Test @MainActor func queueIsBoundedWhileDrainIsBlocked() async throws {
        let root = FileManager.default.temporaryDirectory
            .appending(path: "costs-notifier-bounded-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        let stateURL = root.appending(path: "state.json")
        let poster = RevokingPoster()
        var cancels = false
        let notifier = QuotaNotifier(poster: poster, stateURL: stateURL, pause: { _ in
            if cancels { throw RetryTestError.cancelled }
            try await Task.sleep(for: .milliseconds(5))
        })
        let broken = try snapshot(#"{"providers":[{"id":"codex","ok":false,"error":"auth","windows":[]}]}"#)

        for _ in 0..<(QuotaNotifier.maxPendingSnapshots + 5) { notifier.evaluate(broken) }
        #expect(notifier.pendingCount == QuotaNotifier.maxPendingSnapshots)

        // Encerra a drenagem para não deixar o poster em loop após o teste.
        cancels = true
        for _ in 0..<100 where notifier.isDraining { try await Task.sleep(for: .milliseconds(5)) }
        #expect(notifier.isDraining == false)
    }

    @Test @MainActor func settingsRevokedDuringRetryDropsSnapshot() async throws {
        let root = FileManager.default.temporaryDirectory
            .appending(path: "costs-notifier-revoked-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        let stateURL = root.appending(path: "state.json")
        let poster = RevokingPoster()
        let notifier = QuotaNotifier(poster: poster, stateURL: stateURL, retryDelay: .milliseconds(100))
        let broken = try snapshot(#"{"providers":[{"id":"codex","ok":false,"error":"auth","windows":[]}]}"#)

        notifier.evaluate(broken)
        for _ in 0..<50 where poster.attempts == 0 { try await Task.sleep(for: .milliseconds(5)) }
        #expect(poster.attempts == 1)
        poster.authorized = false
        try await Task.sleep(for: .milliseconds(350))

        #expect(poster.attempts == 1)
        #expect(NotifierStateStore.load(from: stateURL).credentialsBad.isEmpty)
    }

    @Test @MainActor func failedPostRetriesWithoutCommittingTransition() async throws {
        let root = FileManager.default.temporaryDirectory
            .appending(path: "costs-notifier-retry-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        let stateURL = root.appending(path: "state.json")
        let poster = RejectingPoster()
        let notifier = QuotaNotifier(poster: poster, stateURL: stateURL, retryDelay: .milliseconds(100))
        let broken = try snapshot(#"{"providers":[{"id":"codex","ok":false,"error":"auth","windows":[]}]}"#)

        notifier.evaluate(broken)
        for _ in 0..<50 where poster.attempts == 0 { try await Task.sleep(for: .milliseconds(5)) }
        try await Task.sleep(for: .milliseconds(20))
        #expect(poster.attempts == 1)
        #expect(poster.acceptedPosts.isEmpty)
        #expect(NotifierStateStore.load(from: stateURL).credentialsBad.isEmpty)

        for _ in 0..<100 where poster.attempts < 2 { try await Task.sleep(for: .milliseconds(5)) }
        try await Task.sleep(for: .milliseconds(20))
        #expect(poster.attempts == 2)
        #expect(poster.acceptedPosts == ["costs-credentials-codex"])
        #expect(NotifierStateStore.load(from: stateURL).credentialsBad["codex"] == true)
    }

    private func snapshot(_ json: String) throws -> StatusSnapshot {
        try JSONDecoder().decode(StatusSnapshot.self, from: Data(json.utf8))
    }
}
