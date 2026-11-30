import Foundation

enum QuotaEventKind: String, CaseIterable { case session, week, month, credentials }

struct QuotaEvent: Equatable {
    let kind: QuotaEventKind
    let providerID: String
    let title: String
    let body: String
    let notificationID: String
}

struct NotifiedState: Codable, Equatable { var credentialsBad: [String: Bool] = [:] }

enum QuotaEvents {
    private static let credentialErrors: Set<String> = ["nocred", "expired", "auth", "nokey"]
    private struct ClassifiedWindow {
        let kind: QuotaEventKind
        let usedPercent: Double
        let resetsAt: Double?
    }

    static func diff(previous: StatusSnapshot?, current: StatusSnapshot,
                     state: inout NotifiedState, now: Date = .now) -> [QuotaEvent] {
        current.providers.flatMap { provider in
            providerEvents(previous: previous, current: provider, state: &state, now: now)
        }
    }

    private static func providerEvents(previous: StatusSnapshot?, current: Provider,
                                       state: inout NotifiedState, now: Date) -> [QuotaEvent] {
        let prior = previous?.providers.first { $0.id == current.id }
        let badNow = hasCredentialError(current)
        let previousBad = hasCredentialError(prior)
        let marked = state.credentialsBad[current.id] == true
        let recovered = current.ok == true && (previousBad || marked)
        var events: [QuotaEvent] = []
        if badNow && !(previousBad || marked) {
            state.credentialsBad[current.id] = true
            events.append(credentialsEvent(current, recovered: false))
        }
        if recovered {
            state.credentialsBad[current.id] = false
            events.append(credentialsEvent(current, recovered: true))
        }
        if badNow && (previousBad || marked) { return [] }
        if previous == nil && !recovered { return events }
        let priorWindows = recovered ? [] : (prior?.windows ?? [])
        let priorCredits = recovered ? nil : prior?.resetsWeek
        events += windowEvents(current, previousWindows: priorWindows, now: now)
        events += weeklyCreditsEvent(current, previous: priorCredits).map { [$0] } ?? []
        return events
    }

    private static func hasCredentialError(_ provider: Provider?) -> Bool {
        guard let provider, provider.ok == false, let error = provider.error else { return false }
        return credentialErrors.contains(error)
    }

    private static func credentialsEvent(_ provider: Provider, recovered: Bool) -> QuotaEvent {
        let name = ProviderCatalog.name(for: provider.id)
        let title = recovered ? "\(name) — cota de volta" : "\(name) — entre novamente"
        let body = recovered ? "Cota de volta." : "Entre novamente: costs auth login \(provider.id)"
        return QuotaEvent(kind: .credentials, providerID: provider.id, title: title, body: body,
                          notificationID: "costs-credentials-\(provider.id)")
    }

    private static func windowEvents(_ provider: Provider, previousWindows: [QuotaWindow],
                                     now: Date) -> [QuotaEvent] {
        provider.windows.compactMap { windowEvent($0, provider: provider,
                                                  previousWindows: previousWindows, now: now) }
    }

    private static func windowEvent(_ window: QuotaWindow, provider: Provider,
                                    previousWindows: [QuotaWindow], now: Date) -> QuotaEvent? {
        guard let kind = eventKind(for: window), let current = classified(window),
              isAvailable(current, now: now) else { return nil }
        let prior = previousWindows.first { $0.label == window.label }
            ?? previousWindows.first { eventKind(for: $0) == kind }
        if let prior {
            guard let previous = classified(prior), previous.kind == kind,
                  previous.usedPercent >= 100 else { return nil }
        }
        return QuotaEvent(kind: kind, providerID: provider.id,
                          title: windowTitle(kind, providerID: provider.id),
                          body: windowBody(kind, window: window, provider: provider, now: now),
                          notificationID: "costs-\(kind.rawValue)-\(provider.id)")
    }

    private static func classified(_ window: QuotaWindow) -> ClassifiedWindow? {
        guard let kind = eventKind(for: window), let used = window.usedPercent,
              used.isFinite else { return nil }
        return ClassifiedWindow(kind: kind, usedPercent: used, resetsAt: window.resetsAt)
    }

    private static func isAvailable(_ window: ClassifiedWindow, now: Date) -> Bool {
        let resetIsFuture = window.resetsAt.map { $0 > now.timeIntervalSince1970 } ?? true
        return window.usedPercent < 100 && resetIsFuture
    }

    private static func eventKind(for window: QuotaWindow) -> QuotaEventKind? {
        guard let kind = window.kind ?? WindowKind.legacyKind(for: window.label) else { return nil }
        return switch kind {
        case .session: .session
        case .week: .week
        case .month: .month
        case .other: nil
        }
    }

    private static func windowTitle(_ kind: QuotaEventKind, providerID: String) -> String {
        let name = ProviderCatalog.name(for: providerID)
        return switch kind {
        case .session: "\(name) — sessão liberada"
        case .week: "\(name) — semanal restaurada"
        case .month: "\(name) — mensal disponível"
        case .credentials: ""
        }
    }

    private static func windowBody(_ kind: QuotaEventKind, window: QuotaWindow,
                                   provider: Provider, now: Date) -> String {
        var body = "\(DisplayFormat.percentage(window.usedPercent)) usado"
        if kind == .session { body += " \(weekContext(provider, now: now))" }
        return body
    }

    private static func weekContext(_ provider: Provider, now: Date) -> String {
        guard let week = provider.windows.first(where: { eventKind(for: $0) == .week }),
              let used = week.usedPercent, used.isFinite else { return "· sem janela semanal" }
        let resetIsFuture = week.resetsAt.map { $0 > now.timeIntervalSince1970 } ?? true
        if used < 100 && resetIsFuture {
            return "· semana: \(DisplayFormat.percentage(100 - used)) sobra"
        }
        guard used >= 100 else { return "· sem janela semanal" }
        let countdown = DisplayFormat.resetCountdown(until: week.resetsAt, now: now)
        return countdown.map { "· semana esgotada (renova \($0))" } ?? "· semana esgotada"
    }

    private static func weeklyCreditsEvent(_ provider: Provider,
                                           previous: ResetCredits?) -> QuotaEvent? {
        guard let available = provider.resetsWeek?.available, available > 0,
              (previous?.available ?? 0) <= 0 else { return nil }
        let expiry = provider.resetsWeek?.nextExpiry.map { " · vence \($0)" } ?? ""
        let name = ProviderCatalog.name(for: provider.id)
        return QuotaEvent(kind: .week, providerID: provider.id,
                          title: "\(name) — semanal restaurada",
                          body: "resets semanais: \(available)\(expiry)",
                          notificationID: "costs-weekcredits-\(provider.id)")
    }
}
