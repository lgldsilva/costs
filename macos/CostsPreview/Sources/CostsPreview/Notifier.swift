import Darwin
import Foundation
import os
import UserNotifications

enum PostError: Error, Equatable { case timedOut }

/// Garante um único resumo por continuation: o callback do centro pode chegar depois do timeout.
private final class ResumeOnce: @unchecked Sendable {
    private let lock = NSLock()
    private var continuation: CheckedContinuation<Void, any Error>?

    init(_ continuation: CheckedContinuation<Void, any Error>) { self.continuation = continuation }

    func resume(with error: (any Error)?) {
        lock.lock()
        let pending = continuation
        continuation = nil
        lock.unlock()
        guard let pending else { return }
        if let error { pending.resume(throwing: error) } else { pending.resume() }
    }
}

@MainActor
protocol NotificationPosting {
    func requestAuthorization() async -> Bool
    func settingsAuthorized() async -> Bool
    func post(id: String, title: String, body: String) async throws
}

struct UNPoster: NotificationPosting {
    private static let authorizationRequestKey = "local.costs.preview.notif-authorized"
    private let authorizationRequest: (UNAuthorizationOptions) async throws -> Bool
    private let settingsProvider: () async -> UNAuthorizationStatus
    private let addNotification: (UNNotificationRequest, @escaping @Sendable (Error?) -> Void) -> Void
    private let defaults: UserDefaults
    /// Teto de espera pelo callback de `add`; vira erro para cair no retry do notificador.
    var postTimeout: Duration = .seconds(10)
    private let logger = Logger(subsystem: "local.costs.preview", category: "quota-events")

    init(
        requestAuthorization: @escaping (UNAuthorizationOptions) async throws -> Bool = { try await UNUserNotificationCenter.current().requestAuthorization(options: $0) },
        settingsAuthorized: @escaping () async -> UNAuthorizationStatus = { await UNUserNotificationCenter.current().notificationSettings().authorizationStatus },
        addNotification: @escaping (UNNotificationRequest, @escaping @Sendable (Error?) -> Void) -> Void = { UNUserNotificationCenter.current().add($0, withCompletionHandler: $1) },
        defaults: UserDefaults = .standard
    ) {
        self.authorizationRequest = requestAuthorization
        self.settingsProvider = settingsAuthorized
        self.addNotification = addNotification
        self.defaults = defaults
    }

    func requestAuthorization() async -> Bool {
        if defaults.bool(forKey: Self.authorizationRequestKey) {
            return await settingsAuthorized()
        }
        do {
            let granted = try await authorizationRequest([.alert, .sound])
            defaults.set(true, forKey: Self.authorizationRequestKey)
            return granted
        } catch {
            logger.error("notification authorization request failed")
            return false
        }
    }

    func settingsAuthorized() async -> Bool {
        await settingsProvider() == .authorized
    }

    func post(id: String, title: String, body: String) async throws {
        let content = UNMutableNotificationContent()
        content.title = title
        content.body = body
        content.sound = .default
        let request = UNNotificationRequest(identifier: id, content: content, trigger: nil)
        // Sem timeout, um callback que nunca volta travaria a drenagem até reiniciar o app.
        do {
            try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, any Error>) in
                let once = ResumeOnce(continuation)
                addNotification(request) { once.resume(with: $0) }
                Task {
                    try? await Task.sleep(for: postTimeout)
                    once.resume(with: PostError.timedOut)
                }
            }
        } catch {
            logger.error("notification post failed")
            throw error
        }
    }
}

struct NoopPoster: NotificationPosting {
    func requestAuthorization() async -> Bool { true }
    func settingsAuthorized() async -> Bool { true }
    func post(id: String, title: String, body: String) async throws {}
}

enum NotifierStateStore {
    static func load(from url: URL) -> NotifiedState {
        guard let data = try? Data(contentsOf: url) else { return NotifiedState() }
        return (try? JSONDecoder().decode(NotifiedState.self, from: data)) ?? NotifiedState()
    }

    static func save(_ state: NotifiedState, to url: URL) throws {
        let fileManager = FileManager.default
        let directory = url.deletingLastPathComponent()
        try fileManager.createDirectory(at: directory, withIntermediateDirectories: true,
                                        attributes: [.posixPermissions: 0o700])
        try fileManager.setAttributes([.posixPermissions: 0o700], ofItemAtPath: directory.path)
        let temporary = directory.appending(path: ".notification-state-\(UUID().uuidString).tmp")
        defer { try? fileManager.removeItem(at: temporary) }
        try JSONEncoder().encode(state).write(to: temporary, options: .withoutOverwriting)
        try fileManager.setAttributes([.posixPermissions: 0o600], ofItemAtPath: temporary.path)
        guard rename(temporary.path, url.path) == 0 else {
            throw POSIXError(POSIXErrorCode(rawValue: errno) ?? .EIO)
        }
    }
}

@MainActor
final class QuotaNotifier: NSObject, UNUserNotificationCenterDelegate {
    private var previous: StatusSnapshot?
    private var state: NotifiedState
    private var pendingSnapshots: [StatusSnapshot] = []
    /// Limite da fila enquanto a drenagem está bloqueada (1 snapshot a cada 300 s).
    static let maxPendingSnapshots = 8
    private(set) var isDraining = false
    var pendingCount: Int { pendingSnapshots.count }
    private let stateURL: URL
    private let poster: any NotificationPosting
    private let retryDelay: Duration
    private let pause: @MainActor (Duration) async throws -> Void
    private let logger = Logger(subsystem: "local.costs.preview", category: "quota-events")

    init(poster: any NotificationPosting = UNPoster(),
         stateURL: URL = FileManager.default.homeDirectoryForCurrentUser
             .appending(path: "Library/Application Support/CostsPreview/notification-state.json"),
         retryDelay: Duration = .seconds(60),
         pause: @escaping @MainActor (Duration) async throws -> Void = { try await Task.sleep(for: $0) }) {
        self.poster = poster
        self.stateURL = stateURL
        self.retryDelay = retryDelay
        self.pause = pause
        state = NotifierStateStore.load(from: stateURL)
        super.init()
    }

    func activate() {
        UNUserNotificationCenter.current().delegate = self
    }

    func requestAuthorization() async -> Bool {
        let granted = await poster.requestAuthorization()
        if !granted { logger.notice("authorization denied") }
        return granted
    }

    func evaluate(_ snapshot: StatusSnapshot) {
        pendingSnapshots.append(snapshot)
        // Fila limitada: descarta o mais antigo que não esteja em processamento. As transições
        // dele se perdem; o diff do seguinte continua sendo contra `previous`.
        if pendingSnapshots.count > Self.maxPendingSnapshots {
            pendingSnapshots.remove(at: isDraining ? 1 : 0)
        }
        guard !isDraining else { return }
        isDraining = true
        Task { @MainActor in await drainSnapshots() }
    }

    private func drainSnapshots() async {
        while let snapshot = pendingSnapshots.first {
            guard await poster.settingsAuthorized() else {
                pendingSnapshots.removeFirst()
                continue
            }
            guard await processSnapshot(snapshot) else {
                isDraining = false
                return
            }
            pendingSnapshots.removeFirst()
        }
        isDraining = false
    }

    /// `false` mantém o snapshot na cabeça da fila e encerra esta drenagem (espera cancelada);
    /// o próximo `evaluate` recomeça por ele.
    private func processSnapshot(_ snapshot: StatusSnapshot) async -> Bool {
        var nextState = state
        let events = QuotaEvents.diff(previous: previous, current: snapshot, state: &nextState)
        while true {
            do {
                for event in events {
                    logger.notice("\(event.kind.rawValue, privacy: .public) \(event.providerID, privacy: .public)")
                    try await poster.post(id: event.notificationID, title: event.title, body: event.body)
                }
                previous = snapshot
                state = nextState
                do { try NotifierStateStore.save(state, to: stateURL) }
                catch { logger.error("state save failed: \(error.localizedDescription, privacy: .public)") }
                return true
            } catch {
                logger.error("notification post retry scheduled")
                do { try await pause(retryDelay) }
                catch { return false }
                // Permissão retirada durante a espera: descarta sem mutação, como no gate inicial.
                guard await poster.settingsAuthorized() else { return true }
            }
        }
    }

    func postSample() {
        logger.notice("sample")
        Task { @MainActor in
            guard await poster.settingsAuthorized() else { return }
            do {
                try await poster.post(id: "costs-session-claude",
                                      title: "Costs Prévia — teste de notificação",
                                      body: "Notificações de quota estão ativas. · semana: teste")
            } catch { logger.error("sample post failed") }
        }
    }

    nonisolated static let foregroundPresentationOptions: UNNotificationPresentationOptions = [.banner, .sound]

    nonisolated func userNotificationCenter(_ center: UNUserNotificationCenter,
                                            willPresent notification: UNNotification,
                                            withCompletionHandler completionHandler: @escaping (UNNotificationPresentationOptions) -> Void) {
        completionHandler(Self.foregroundPresentationOptions)
    }
}
