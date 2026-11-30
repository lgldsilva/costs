import Foundation
import Testing
import UserNotifications
@testable import CostsPreview

@MainActor
private final class RecordingPoster: NotificationPosting {
    struct Posted: Equatable {
        let id: String
        let title: String
        let body: String
    }

    var authorizationGranted = true
    var settingsGranted = true
    var requestCount = 0
    var settingsCount = 0
    var posts: [Posted] = []

    func requestAuthorization() async -> Bool {
        requestCount += 1
        return authorizationGranted
    }

    func settingsAuthorized() async -> Bool {
        settingsCount += 1
        return settingsGranted
    }

    func post(id: String, title: String, body: String) async throws {
        posts.append(Posted(id: id, title: title, body: body))
    }
}

private enum TestPosterError: Error { case failed }

@Suite("Notificações nativas")
struct NotifierTests {
    private let latchKey = "local.costs.preview.notif-authorized"
    @Test @MainActor func evaluatePostsAndPersistsCredentialTransitions() async throws {
        let root = try temporaryRoot()
        defer { try? FileManager.default.removeItem(at: root) }
        let stateURL = root.appending(path: "notification-state.json")
        let poster = RecordingPoster()
        let notifier = QuotaNotifier(poster: poster, stateURL: stateURL)

        notifier.evaluate(try brokenSnapshot())
        try await waitForPosts(1, poster: poster)
        #expect(poster.posts.first?.id == "costs-credentials-codex")
        #expect(poster.posts.first?.body == "Entre novamente: costs auth login codex")
        #expect(NotifierStateStore.load(from: stateURL).credentialsBad["codex"] == true)

        notifier.evaluate(try availableSnapshot())
        try await waitForPosts(4, poster: poster)
        #expect(Set(poster.posts.dropFirst().map(\.id)) == Set([
            "costs-credentials-codex", "costs-session-codex", "costs-week-codex",
        ]))
        #expect(NotifierStateStore.load(from: stateURL).credentialsBad["codex"] == false)
        #expect(poster.settingsCount == 2)
    }
    @Test @MainActor func evaluateGatesPostingOnCurrentSettings() async throws {
        let root = try temporaryRoot()
        defer { try? FileManager.default.removeItem(at: root) }
        let stateURL = root.appending(path: "state.json")
        let poster = RecordingPoster()
        poster.settingsGranted = false
        let notifier = QuotaNotifier(poster: poster, stateURL: stateURL)

        notifier.evaluate(try brokenSnapshot())
        try await settleTasks()
        #expect(poster.posts.isEmpty)
        #expect(poster.settingsCount == 1)
        #expect(NotifierStateStore.load(from: stateURL).credentialsBad.isEmpty)

        poster.settingsGranted = true
        notifier.evaluate(try availableSnapshot())
        try await settleTasks()
        #expect(poster.posts.isEmpty)
        #expect(poster.settingsCount == 2)
    }
    @Test @MainActor func deniedSettingsDoNotConsumeBrokenSnapshot() async throws {
        let root = try temporaryRoot()
        defer { try? FileManager.default.removeItem(at: root) }
        let stateURL = root.appending(path: "state.json")
        let poster = RecordingPoster()
        poster.settingsGranted = false
        let notifier = QuotaNotifier(poster: poster, stateURL: stateURL)
        let broken = try brokenSnapshot()

        notifier.evaluate(broken)
        try await settleTasks()
        #expect(poster.posts.isEmpty)
        #expect(NotifierStateStore.load(from: stateURL).credentialsBad.isEmpty)

        poster.settingsGranted = true
        notifier.evaluate(broken)
        try await waitForPosts(1, poster: poster)
        #expect(poster.posts.first?.id == "costs-credentials-codex")
        #expect(NotifierStateStore.load(from: stateURL).credentialsBad["codex"] == true)
        #expect(poster.settingsCount == 2)
    }
    @Test @MainActor func postSampleOnlyPostsWhenAuthorized() async throws {
        let poster = RecordingPoster()
        poster.settingsGranted = false
        let stateURL = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        let notifier = QuotaNotifier(poster: poster, stateURL: stateURL)

        notifier.postSample()
        try await settleTasks()
        #expect(poster.posts.isEmpty)
        #expect(poster.settingsCount == 1)

        poster.settingsGranted = true
        notifier.postSample()
        try await waitForPosts(1, poster: poster)
        #expect(poster.posts.first == RecordingPoster.Posted(
            id: "costs-session-claude",
            title: "Costs Prévia — teste de notificação",
            body: "Notificações de quota estão ativas. · semana: teste"
        ))
    }
    @Test @MainActor func requestAuthorizationForwardsGrantAndDenial() async throws {
        let poster = RecordingPoster()
        poster.authorizationGranted = false
        let stateURL = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        let notifier = QuotaNotifier(poster: poster, stateURL: stateURL)

        #expect(await notifier.requestAuthorization() == false)
        poster.authorizationGranted = true
        #expect(await notifier.requestAuthorization() == true)
        #expect(poster.requestCount == 2)
    }
    @Test @MainActor func noopPosterAndPersistedRecoveryWork() async throws {
        let root = try temporaryRoot()
        defer { try? FileManager.default.removeItem(at: root) }
        let stateURL = root.appending(path: "state.json")
        try NotifierStateStore.save(NotifiedState(credentialsBad: ["codex": true]), to: stateURL)
        let poster = NoopPoster()
        #expect(await poster.requestAuthorization())
        #expect(await poster.settingsAuthorized())
        try await poster.post(id: "noop", title: "noop", body: "noop")

        let notifier = QuotaNotifier(poster: poster, stateURL: stateURL)
        notifier.evaluate(try availableSnapshot())
        try await settleTasks()
        #expect(NotifierStateStore.load(from: stateURL).credentialsBad["codex"] == false)
    }
    @Test @MainActor func stateSaveFailureDoesNotSuppressPosting() async throws {
        let root = try temporaryRoot()
        defer { try? FileManager.default.removeItem(at: root) }
        let blocker = root.appending(path: "blocker")
        try Data().write(to: blocker)
        let poster = RecordingPoster()
        let notifier = QuotaNotifier(poster: poster, stateURL: blocker.appending(path: "state.json"))

        notifier.evaluate(try brokenSnapshot())
        try await waitForPosts(1, poster: poster)
        #expect(poster.posts.first?.id == "costs-credentials-codex")
    }
    @Test func foregroundOptionsKeepBannerAndSound() {
        #expect(QuotaNotifier.foregroundPresentationOptions == [.banner, .sound])
    }
    @Test func renameFailureRemovesTemporaryState() throws {
        let root = try temporaryRoot()
        defer { try? FileManager.default.removeItem(at: root) }
        let destination = root.appending(path: "state.json")
        try FileManager.default.createDirectory(at: destination, withIntermediateDirectories: true)

        #expect(throws: (any Error).self) {
            try NotifierStateStore.save(NotifiedState(), to: destination)
        }
        #expect(try FileManager.default.contentsOfDirectory(atPath: root.path) == ["state.json"])
    }
    @Test @MainActor func unPosterLatchesCompletedRequestAndReadsSettings() async throws {
        let (defaults, suite) = try isolatedDefaults()
        defer { defaults.removePersistentDomain(forName: suite) }
        var requests = 0
        var settings = 0
        var requestedOptions: UNAuthorizationOptions?
        let poster = UNPoster(
            requestAuthorization: { options in requests += 1; requestedOptions = options; return true },
            settingsAuthorized: { settings += 1; return .authorized },
            addNotification: { _, _ in },
            defaults: defaults
        )

        #expect(await poster.requestAuthorization())
        #expect(defaults.bool(forKey: latchKey))
        #expect(await poster.requestAuthorization())
        #expect(requests == 1)
        #expect(settings == 1)
        #expect(requestedOptions == [.alert, .sound])
        #expect(await poster.settingsAuthorized())
        #expect(settings == 2)
    }
    @Test @MainActor func unPosterDeniedStillLatchesWithoutAnotherPrompt() async throws {
        let (defaults, suite) = try isolatedDefaults()
        defer { defaults.removePersistentDomain(forName: suite) }
        var requests = 0
        let poster = UNPoster(
            requestAuthorization: { _ in requests += 1; return false },
            settingsAuthorized: { .denied },
            addNotification: { _, _ in },
            defaults: defaults
        )

        #expect(await poster.requestAuthorization() == false)
        #expect(await poster.requestAuthorization() == false)
        #expect(requests == 1)
        #expect(defaults.bool(forKey: latchKey))
    }
    @Test @MainActor func unPosterRequestErrorDoesNotLatch() async throws {
        let (defaults, suite) = try isolatedDefaults()
        defer { defaults.removePersistentDomain(forName: suite) }
        var requests = 0
        let poster = UNPoster(
            requestAuthorization: { _ in requests += 1; throw TestPosterError.failed },
            settingsAuthorized: { .authorized },
            addNotification: { _, _ in },
            defaults: defaults
        )

        #expect(await poster.requestAuthorization() == false)
        #expect(!defaults.bool(forKey: latchKey))
        #expect(await poster.requestAuthorization() == false)
        #expect(requests == 2)
        #expect(!defaults.bool(forKey: latchKey))
    }
    @Test @MainActor func unPosterBuildsContentAndHandlesAddFailure() async throws {
        let (defaults, suite) = try isolatedDefaults()
        defer { defaults.removePersistentDomain(forName: suite) }
        var captured: UNNotificationRequest?
        var shouldFail = false
        let poster = UNPoster(
            requestAuthorization: { _ in true },
            settingsAuthorized: { .authorized },
            addNotification: { request, completion in
                captured = request
                completion(shouldFail ? TestPosterError.failed : nil)
            },
            defaults: defaults
        )

        shouldFail = true
        await #expect(throws: TestPosterError.self) {
            try await poster.post(id: "costs-test", title: "Título", body: "Corpo")
        }
        shouldFail = false
        try await poster.post(id: "costs-test", title: "Título", body: "Corpo")
        let request = try #require(captured)
        #expect(request.identifier == "costs-test")
        #expect(request.content.title == "Título")
        #expect(request.content.body == "Corpo")
        #expect(request.content.sound == .default)
        #expect(request.trigger == nil)
    }

    private func temporaryRoot() throws -> URL {
        let root = FileManager.default.temporaryDirectory
            .appending(path: "costs-notifier-tests-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        return root
    }

    private func isolatedDefaults() throws -> (UserDefaults, String) {
        let suite = "local.costs.preview.tests.\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defaults.removePersistentDomain(forName: suite)
        return (defaults, suite)
    }

    @MainActor
    private func waitForPosts(_ count: Int, poster: RecordingPoster) async throws {
        await Task.yield()
        for _ in 0..<50 where poster.posts.count < count {
            try await Task.sleep(for: .milliseconds(10))
        }
        #expect(poster.posts.count == count)
    }

    private func settleTasks() async throws { try await Task.sleep(for: .milliseconds(30)) }

    private func brokenSnapshot() throws -> StatusSnapshot {
        try snapshot(#"{"providers":[{"id":"codex","ok":false,"error":"auth","windows":[]}]}"#)
    }

    private func availableSnapshot() throws -> StatusSnapshot {
        try snapshot(#"""
        {"providers":[{"id":"codex","ok":true,"windows":[
          {"label":"5h","used_pct":22,"resets_at":1800003600},
          {"label":"sem","used_pct":30,"resets_at":1800007200}]}]}
        """#)
    }

    private func snapshot(_ json: String) throws -> StatusSnapshot {
        try JSONDecoder().decode(StatusSnapshot.self, from: Data(json.utf8))
    }
}
