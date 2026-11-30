import Foundation
import Testing
@testable import CostsPreview

@Suite("Login pelo Terminal")
struct TerminalLoginTests {
    private let costs = URL(fileURLWithPath: "/Users/o'neil/.local/bin/costs")

    @Test func statusLoginFlagDecodesAndDefaultsToNil() throws {
        let data = Data(#"{"providers":[{"id":"opencode-go","ok":false,"login":true},{"id":"zai"}]}"#.utf8)
        let snapshot = try JSONDecoder().decode(StatusSnapshot.self, from: data)
        #expect(snapshot.providers.map(\.login) == [true, nil])
    }

    @Test func scriptQuotesPathsAndDeletesItself() {
        let script = TerminalLogin.script(executable: costs, provider: "opencode-go")
        #expect(script.hasPrefix("#!/bin/bash\nrm -f -- \"$0\"\n"))
        #expect(script.contains(#"'/Users/o'\''neil/.local/bin/costs' auth login 'opencode-go' --pause"#))
    }

    @Test func onlyPlainProviderIdsReachTheShell() {
        #expect(TerminalLogin.isValidProvider("opencode-go"))
        #expect(TerminalLogin.isValidProvider("zai2"))
        for bad in ["", "Zai", "zai;rm", "a b", "x'y", "ç"] {
            #expect(!TerminalLogin.isValidProvider(bad), "\(bad)")
        }
        #expect(throws: TerminalLogin.Failure.self) {
            try TerminalLogin.launch(provider: "x;y", executable: costs, directory: FileManager.default.temporaryDirectory) { _ in
                Issue.record("não deveria abrir")
            }
        }
    }

    @Test func launchWritesAnExecutableScriptAndOpensIt() throws {
        let dir = try temporaryDirectory()
        var opened: URL?
        let url = try TerminalLogin.launch(provider: "claude", executable: costs, directory: dir) { opened = $0 }
        #expect(opened == url)
        #expect(url.pathExtension == "command")
        let mode = try FileManager.default.attributesOfItem(atPath: url.path)[.posixPermissions] as? Int
        #expect(mode == 0o700)
        #expect(try String(contentsOf: url, encoding: .utf8) == TerminalLogin.script(executable: costs, provider: "claude"))
    }

    @Test func failedOpenRemovesTheScript() throws {
        let dir = try temporaryDirectory()
        struct Boom: Error {}
        #expect(throws: Boom.self) {
            try TerminalLogin.launch(provider: "zai", executable: costs, directory: dir) { _ in throw Boom() }
        }
        #expect(try FileManager.default.contentsOfDirectory(atPath: dir.path).isEmpty)
    }

    @Test @MainActor func modelLaunchesLoginOnlyOutsideFixtureMode() {
        let loader = StatusLoader(snapshotURL: nil, executableURL: costs)
        let model = PreviewModel(loader: loader, isFixture: false)
        var calls: [(String, URL)] = []
        model.launchLogin = { calls.append(($0, $1)) }
        model.login("zai")
        #expect(calls.map(\.0) == ["zai"])
        #expect(calls.first?.1 == costs)
        #expect(model.reloadAfterLogin)

        model.launchLogin = { _, _ in throw TerminalLogin.Failure.invalidProvider("zai") }
        model.login("zai")
        #expect(model.errorMessage?.contains("Não foi possível abrir o login") == true)

        let fixture = PreviewModel(loader: loader, isFixture: true)
        fixture.launchLogin = { _, _ in Issue.record("fixture não abre login") }
        fixture.login("zai")
        #expect(!fixture.reloadAfterLogin)
    }

    @Test func commandHintFindsOnlyCostsCommands() {
        #expect(CommandHint.command(in: "renove: costs auth login opencode-go") == "costs auth login opencode-go")
        #expect(CommandHint.command(in: "rode `costs quota --refresh`.") == "costs quota --refresh")
        #expect(CommandHint.command(in: "costs doctor") == "costs doctor")
        #expect(CommandHint.command(in: "abra o Antigravity CLI (agy) e entre na conta: a cota vem de agy /usage") == nil)
        #expect(CommandHint.command(in: "os costs subiram") == nil)
        #expect(CommandHint.command(in: "Não foi possível ler costs status.") == "costs status")
        #expect(CommandHint.command(in: "subcosts auth") == nil)
    }

    @Test @MainActor func copyCommandWritesClipboardAndClearsFeedback() async throws {
        let model = PreviewModel(loader: StatusLoader(snapshotURL: nil, executableURL: costs), isFixture: false)
        var clipboard: [String] = []
        model.writeClipboard = { clipboard.append($0) }
        model.copyCommand("costs auth login zai", feedback: .milliseconds(20))
        #expect(clipboard == ["costs auth login zai"])
        #expect(model.copiedCommand == "costs auth login zai")
        for _ in 0..<50 where model.copiedCommand != nil { try await Task.sleep(for: .milliseconds(10)) }
        #expect(model.copiedCommand == nil)
    }

    private func temporaryDirectory() throws -> URL {
        let dir = FileManager.default.temporaryDirectory.appending(path: "costs-login-tests-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        return dir
    }
}
