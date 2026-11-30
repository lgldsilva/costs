import Foundation
import Testing
@testable import CostsPreview

@MainActor
private final class DelayedSettingsPoster: NotificationPosting {
    private(set) var settingsCalls = 0
    private(set) var posts: [String] = []

    func requestAuthorization() async -> Bool { true }

    func settingsAuthorized() async -> Bool {
        settingsCalls += 1
        if settingsCalls == 1 { try? await Task.sleep(for: .milliseconds(100)) }
        return true
    }

    func post(id: String, title: String, body: String) async throws { posts.append(id) }
}

@Suite("Serialização das notificações")
struct NotifierConcurrencyTests {
    @Test @MainActor func evaluationsAreSerializedInCallOrder() async throws {
        let root = FileManager.default.temporaryDirectory
            .appending(path: "costs-notifier-order-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        let poster = DelayedSettingsPoster()
        let notifier = QuotaNotifier(poster: poster, stateURL: root.appending(path: "state.json"))
        let previous = try snapshot(#"{"providers":[{"id":"claude","ok":true,"windows":[{"label":"5h","used_pct":100}]}]}"#)
        let current = try snapshot(#"{"providers":[{"id":"claude","ok":true,"windows":[{"label":"5h","used_pct":22}]}]}"#)

        notifier.evaluate(previous)
        notifier.evaluate(current)

        for _ in 0..<100 where poster.posts.isEmpty { try await Task.sleep(for: .milliseconds(10)) }
        #expect(poster.posts == ["costs-session-claude"])
        #expect(poster.settingsCalls == 2)
    }

    private func snapshot(_ json: String) throws -> StatusSnapshot {
        try JSONDecoder().decode(StatusSnapshot.self, from: Data(json.utf8))
    }
}
