import Foundation

/// Runs `costs auth login <provider>` in the user's terminal. The command reads the API key
/// without echo (or runs the harness OAuth login), which a status-item popover cannot host,
/// so the app hands it a self-deleting `.command` script opened by the default terminal.
enum TerminalLogin {
    enum Failure: LocalizedError {
        case invalidProvider(String)
        var errorDescription: String? {
            switch self {
            case .invalidProvider(let id): "Provedor inválido para login: \(id)"
            }
        }
    }

    /// Provider ids come from `costs status`; only `[a-z0-9-]` reaches the shell.
    static func isValidProvider(_ id: String) -> Bool {
        !id.isEmpty && id.unicodeScalars.allSatisfy { ("a"..."z").contains($0) || ("0"..."9").contains($0) || $0 == "-" }
    }

    static func shellQuote(_ value: String) -> String {
        "'" + value.replacingOccurrences(of: "'", with: #"'\''"#) + "'"
    }

    /// The script removes itself first, so it is gone even if the login is interrupted.
    static func script(executable: URL, provider: String) -> String {
        """
        #!/bin/bash
        rm -f -- "$0"
        \(shellQuote(executable.path)) auth login \(shellQuote(provider)) --pause

        """
    }

    /// Writes the script (0700) into `directory` and hands it to `open`.
    @discardableResult
    static func launch(
        provider: String,
        executable: URL,
        directory: URL = FileManager.default.temporaryDirectory,
        open: (URL) throws -> Void = openWithDefaultTerminal
    ) throws -> URL {
        guard isValidProvider(provider) else { throw Failure.invalidProvider(provider) }
        let url = directory.appending(path: "costs-login-\(provider)-\(UUID().uuidString).command")
        try Data(script(executable: executable, provider: provider).utf8).write(to: url, options: .withoutOverwriting)
        do {
            try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: url.path)
            try open(url)
        } catch {
            try? FileManager.default.removeItem(at: url)
            throw error
        }
        return url
    }

    /// `.command` files open in the terminal the user picked as default (Terminal.app otherwise).
    static func openWithDefaultTerminal(_ url: URL) throws {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: "/usr/bin/open")
        process.arguments = [url.path]
        try process.run()
    }
}

/// Finds the `costs …` command inside an error or hint ("renove: costs auth login zai").
enum CommandHint {
    /// `costs` subcommands, so prose such as "os costs subiram" is not taken for a command.
    static let subcommands: Set<String> = [
        "sync", "report", "breakdown", "quota", "auth", "menubar", "status", "prices", "repricing", "doctor",
        "history", "runs", "backup", "collect", "migrate", "install-service", "uninstall-service",
    ]

    static func command(in message: String) -> String? {
        for match in message.matches(of: /(?:^|[\s:`(])(costs\s+([a-z-]+)[^\n`)]*)/) where subcommands.contains(String(match.2)) {
            return String(match.1).trimmingCharacters(in: .whitespaces.union(CharacterSet(charactersIn: ".,;")))
        }
        return nil
    }
}
