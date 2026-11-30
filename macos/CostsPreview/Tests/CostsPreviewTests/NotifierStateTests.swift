import Foundation
import Testing
@testable import CostsPreview

@Suite("Persistência do estado de notificações")
struct NotifierStateTests {
    @Test func stateRoundTripUsesTemporaryRenameAndRestrictsPermissions() throws {
        let fileManager = FileManager.default
        let root = fileManager.temporaryDirectory.appending(path: "costs-notifier-state-\(UUID().uuidString)")
        try fileManager.createDirectory(
            at: root,
            withIntermediateDirectories: true,
            attributes: [.posixPermissions: 0o700]
        )
        defer { try? fileManager.removeItem(at: root) }
        let stateURL = root.appending(path: "notification-state.json")
        let expected = NotifiedState(credentialsBad: ["codex": true, "xai": false])

        try NotifierStateStore.save(expected, to: stateURL)

        #expect(NotifierStateStore.load(from: stateURL) == expected)
        #expect(try permissions(of: stateURL) == 0o600)
        #expect(try fileManager.contentsOfDirectory(atPath: root.path) == ["notification-state.json"])
    }

    @Test func unreadableStateFileReturnsEmptyState() throws {
        let fileManager = FileManager.default
        let root = fileManager.temporaryDirectory.appending(path: "costs-notifier-state-\(UUID().uuidString)")
        try fileManager.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? fileManager.removeItem(at: root) }
        let stateURL = root.appending(path: "notification-state.json")
        try Data(#"{"credentialsBad":{"codex":true}}"#.utf8).write(to: stateURL)
        try fileManager.setAttributes([.posixPermissions: 0o000], ofItemAtPath: stateURL.path)

        #expect(NotifierStateStore.load(from: stateURL) == NotifiedState())
    }

    private func permissions(of url: URL) throws -> Int {
        let attributes = try FileManager.default.attributesOfItem(atPath: url.path)
        return try #require(attributes[.posixPermissions] as? Int)
    }
}
