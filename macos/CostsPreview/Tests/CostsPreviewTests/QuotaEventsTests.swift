import Foundation
import Testing
@testable import CostsPreview

// NOSONAR: C1's 18 pinned regressions share one file so each JSON fixture stays beside its contract assertions.
@Suite("Transições de quota")
struct QuotaEventsTests {
    private let now = Date(timeIntervalSince1970: 1_800_000_000)
    private var futureReset: Double { now.timeIntervalSince1970 + 3_600 }

    @Test func sessionRestoredFiresEvent() throws {
        let previous = try snapshot(#"{"id":"claude","ok":true,"windows":[{"label":"5h","used_pct":100,"resets_at":1800003600}]}"#)
        let current = try snapshot(#"{"id":"claude","ok":true,"windows":[{"label":"5h","used_pct":22,"resets_at":1800003600}]}"#)
        var state = NotifiedState()

        let event = try onlyEvent(diff(previous: previous, current: current, state: &state), kind: .session)

        #expect(event.providerID == "claude")
        #expect(event.notificationID == "costs-session-claude")
        #expect(event.body.contains("22%"))
    }

    @Test func sessionEventCarriesWeekContext() throws {
        let previousExhausted = try sessionAndWeek(sessionUsed: 100, weekUsed: 100, weekReset: futureReset + 3_600)
        let currentExhausted = try sessionAndWeek(sessionUsed: 22, weekUsed: 100, weekReset: futureReset + 3_600)
        var exhaustedState = NotifiedState()

        let exhausted = try onlyEvent(
            diff(previous: previousExhausted, current: currentExhausted, state: &exhaustedState),
            kind: .session
        )
        #expect(exhausted.body.contains("semana esgotada (renova em 2h 0m)"))

        let previousAvailable = try sessionAndWeek(sessionUsed: 100, weekUsed: 30, weekReset: futureReset)
        let currentAvailable = try sessionAndWeek(sessionUsed: 22, weekUsed: 30, weekReset: futureReset)
        var availableState = NotifiedState()

        let available = try onlyEvent(
            diff(previous: previousAvailable, current: currentAvailable, state: &availableState),
            kind: .session
        )
        #expect(available.body.contains("semana: 70% sobra"))
    }

    @Test func weekRestoredFiresEvent() throws {
        let previous = try snapshot(#"{"id":"claude","windows":[{"label":"sem","used_pct":100,"resets_at":1800003600}]}"#)
        let current = try snapshot(#"{"id":"claude","windows":[{"label":"sem","used_pct":30,"resets_at":1800003600}]}"#)
        var state = NotifiedState()

        let event = try onlyEvent(diff(previous: previous, current: current, state: &state), kind: .week)

        #expect(event.providerID == "claude")
        #expect(event.notificationID == "costs-week-claude")
        #expect(event.body.contains("30%"))
    }

    @Test func monthRestoredFiresEvent() throws {
        let previous = try snapshot(#"{"id":"zai","windows":[{"label":"mcp","kind":"month","used_pct":100,"resets_at":1800003600}]}"#)
        let current = try snapshot(#"{"id":"zai","windows":[{"label":"mcp","kind":"month","used_pct":10,"resets_at":1800003600}]}"#)
        var state = NotifiedState()

        let event = try onlyEvent(diff(previous: previous, current: current, state: &state), kind: .month)

        #expect(event.providerID == "zai")
        #expect(event.notificationID == "costs-month-zai")
        #expect(event.body.contains("10%"))
    }

    @Test func weeklyResetCreditsAvailableFiresEvent() throws {
        let previousWithoutCredits = try snapshot(#"{"id":"claude","windows":[]}"#)
        let currentWithCredits = try snapshot(#"{"id":"claude","windows":[],"resets_week":{"available":3,"next_expiry":"amanhã","expiry_groups":null}}"#)
        var creditsOnlyState = NotifiedState()

        let creditsOnly = try onlyEvent(
            diff(previous: previousWithoutCredits, current: currentWithCredits, state: &creditsOnlyState),
            kind: .week
        )
        #expect(creditsOnly.notificationID == "costs-weekcredits-claude")
        #expect(creditsOnly.body.contains("resets semanais: 3 · vence amanhã"))

        let previousWindow = try snapshot(#"{"id":"claude","windows":[{"label":"sem","used_pct":100,"resets_at":1800003600}]}"#)
        let currentBoth = try snapshot(#"{"id":"claude","windows":[{"label":"sem","used_pct":30,"resets_at":1800003600}],"resets_week":{"available":3,"next_expiry":"amanhã","expiry_groups":null}}"#)
        var bothState = NotifiedState()

        let both = diff(previous: previousWindow, current: currentBoth, state: &bothState)
        #expect(both.map(\.kind) == [.week, .week])
        #expect(both.map(\.notificationID) == ["costs-week-claude", "costs-weekcredits-claude"])
    }

    @Test func credentialsBadFiresEventWithLoginCommand() throws {
        let previous = try snapshot(#"{"id":"codex","ok":true,"windows":[]}"#)
        let current = try snapshot(#"{"id":"codex","ok":false,"error":"auth","error_text":"Falha transitória qualquer","windows":[]}"#)
        let provider = try #require(current.providers.first)
        #expect(provider.error == "auth")
        var state = NotifiedState()

        let event = try onlyEvent(diff(previous: previous, current: current, state: &state), kind: .credentials)

        #expect(event.providerID == "codex")
        #expect(event.notificationID == "costs-credentials-codex")
        #expect(event.body == "Entre novamente: costs auth login codex")
        #expect(state.credentialsBad["codex"] == true)
    }

    @Test func credentialsBadDoesNotRefireWhileStillBad() throws {
        let previous = try snapshot(#"{"id":"codex","ok":false,"error":"auth","windows":[]}"#)
        let current = try snapshot(#"{"id":"codex","ok":false,"error":"auth","windows":[]}"#)
        var state = NotifiedState(credentialsBad: ["codex": true])

        let events = diff(previous: previous, current: current, state: &state)

        #expect(events.isEmpty)
        #expect(state.credentialsBad["codex"] == true)
    }

    @Test func credentialsStillBadSuppressesChangedWindows() throws {
        let previous = try snapshot(#"{"id":"codex","ok":false,"error":"auth","windows":[{"label":"5h","used_pct":100,"resets_at":1800003600}]}"#)
        let current = try snapshot(#"{"id":"codex","ok":false,"error":"auth","windows":[{"label":"5h","used_pct":22,"resets_at":1800003600}]}"#)
        var unmarked = NotifiedState()
        var marked = NotifiedState(credentialsBad: ["codex": true])

        #expect(diff(previous: previous, current: current, state: &unmarked).isEmpty)
        #expect(unmarked.credentialsBad.isEmpty)
        #expect(diff(previous: previous, current: current, state: &marked).isEmpty)
        #expect(marked.credentialsBad["codex"] == true)
    }

    @Test func recoveredProviderFiresWindowEventsWithContext() throws {
        let previous = try snapshot(#"{"id":"codex","ok":false,"error":"auth","windows":[]}"#)
        let current = try availableProvider("codex")
        var state = NotifiedState()

        let events = diff(previous: previous, current: current, state: &state)
        #expect(events.count == 3)
        let recovered = try event(events, kind: .credentials)
        let session = try event(events, kind: .session)
        let week = try event(events, kind: .week)
        #expect(recovered.title == "Codex — cota de volta")
        #expect(session.body.contains("22%"))
        #expect(session.body.contains("semana: 70% sobra"))
        #expect(week.body.contains("30%"))
        #expect(state.credentialsBad["codex"] == false)
    }

    @Test func credentialsRecoveredClearsState() throws {
        let previous = try snapshot(#"{"id":"codex","ok":false,"error":"auth","windows":[]}"#)
        let current = try availableProvider("codex")
        var state = NotifiedState(credentialsBad: ["codex": true])

        let events = diff(previous: previous, current: current, state: &state)

        #expect(events.contains { $0.kind == .credentials })
        #expect(state.credentialsBad["codex"] == false)
    }

    @Test func cleanLaunchSeedsSilently() throws {
        let current = try snapshot(#"""
        {"providers":[
          {"id":"claude","ok":true,"windows":[
            {"label":"5h","kind":null,"used_pct":0.0,"spare_pct":null,"resets_at":null}]},
          {"id":"zai","ok":true,"windows":[],"resets_week":{"available":3,"next_expiry":null,"expiry_groups":null}}
        ]}
        """#)
        let claude = try #require(current.providers.first { $0.id == "claude" })
        let zai = try #require(current.providers.first { $0.id == "zai" })
        #expect(claude.windows.first?.usedPercent == 0)
        #expect(claude.windows.first?.sparePercent == nil)
        #expect(claude.windows.first?.resetsAt == nil)
        #expect(zai.resetsWeek?.available == 3)
        var state = NotifiedState()

        let events = diff(previous: nil, current: current, state: &state)

        #expect(events.isEmpty)
        #expect(state.credentialsBad.isEmpty)
    }

    @Test func launchRecoversPersistedBad() throws {
        let current = try availableProvider("xai")
        var state = NotifiedState(credentialsBad: ["xai": true])

        let events = diff(previous: nil, current: current, state: &state)

        #expect(events.count == 3)
        let recovered = try event(events, kind: .credentials)
        let session = try event(events, kind: .session)
        let week = try event(events, kind: .week)
        #expect(recovered.title == "Grok — cota de volta")
        #expect(session.body.contains("22%"))
        #expect(session.body.contains("semana: 70% sobra"))
        #expect(week.body.contains("30%"))
        #expect(state.credentialsBad["xai"] == false)
    }

    @Test func launchWithBrokenCredentialsFiresAndMarks() throws {
        let broken = try snapshot(#"""
        {"providers":[
          {"id":"codex","ok":false,"error":"auth","windows":[]},
          {"id":"claude","ok":true,"windows":[
            {"label":"5h","kind":null,"used_pct":0.0,"spare_pct":null,"resets_at":null}]},
          {"id":"zai","ok":true,"windows":[],"resets_week":{"available":3,"next_expiry":null,"expiry_groups":null}}
        ]}
        """#)
        var state = NotifiedState()

        let brokenEvents = diff(previous: nil, current: broken, state: &state)
        let bad = try onlyEvent(brokenEvents, kind: .credentials)
        #expect(bad.providerID == "codex")
        #expect(bad.body == "Entre novamente: costs auth login codex")
        #expect(state.credentialsBad["codex"] == true)

        let recovered = try snapshot(#"""
        {"providers":[
          {"id":"codex","ok":true,"windows":[
            {"label":"5h","used_pct":22,"resets_at":1800003600},
            {"label":"sem","used_pct":30,"resets_at":1800007200}]},
          {"id":"claude","ok":true,"windows":[
            {"label":"5h","kind":null,"used_pct":0.0,"spare_pct":null,"resets_at":null}]},
          {"id":"zai","ok":true,"windows":[],"resets_week":{"available":3,"next_expiry":null,"expiry_groups":null}}
        ]}
        """#)
        let recoveryEvents = diff(previous: broken, current: recovered, state: &state)
        #expect(recoveryEvents.count == 3)
        let recovery = try event(recoveryEvents, kind: .credentials)
        let session = try event(recoveryEvents, kind: .session)
        let week = try event(recoveryEvents, kind: .week)
        #expect(recovery.title == "Codex — cota de volta")
        #expect(session.body.contains("22%"))
        #expect(session.body.contains("semana: 70% sobra"))
        #expect(week.body.contains("30%"))
        #expect(state.credentialsBad["codex"] == false)
    }

    @Test func transientHttpFailureStaysSilent() throws {
        let healthy = try snapshot(#"{"id":"codex","ok":true,"windows":[{"label":"5h","used_pct":100,"resets_at":1800003600}]}"#)
        let http = try snapshot(#"{"id":"codex","ok":false,"error":"http","windows":[{"label":"5h","used_pct":100,"resets_at":1800003600}]}"#)
        let bad = try snapshot(#"{"id":"codex","ok":false,"error":"auth","windows":[]}"#)
        let restored = try availableProvider("codex")
        let httpProvider = try #require(http.providers.first)
        #expect(httpProvider.error == "http")
        var state = NotifiedState()

        #expect(diff(previous: healthy, current: http, state: &state).isEmpty)
        #expect(state.credentialsBad.isEmpty)
        #expect(diff(previous: http, current: healthy, state: &state).isEmpty)
        #expect(state.credentialsBad.isEmpty)

        var marked = NotifiedState(credentialsBad: ["codex": true])
        #expect(diff(previous: bad, current: http, state: &marked).isEmpty)
        #expect(marked.credentialsBad["codex"] == true)

        let events = diff(previous: http, current: restored, state: &marked)
        #expect(events.count == 3)
        let recovery = try event(events, kind: .credentials)
        let session = try event(events, kind: .session)
        let week = try event(events, kind: .week)
        #expect(recovery.title == "Codex — cota de volta")
        #expect(session.body.contains("22%"))
        #expect(session.body.contains("semana: 70% sobra"))
        #expect(week.body.contains("30%"))
        #expect(marked.credentialsBad["codex"] == false)
    }

    @Test func unchangedSnapshotsDoNotRefire() throws {
        let stable = try availableProvider("claude")
        var state = NotifiedState()
        #expect(diff(previous: stable, current: stable, state: &state).isEmpty)
        #expect(diff(previous: stable, current: stable, state: &state).isEmpty)

        let bad = try snapshot(#"{"id":"codex","ok":false,"error":"auth","windows":[]}"#)
        #expect(diff(previous: nil, current: bad, state: &state).count == 1)
        #expect(diff(previous: bad, current: bad, state: &state).isEmpty)
        #expect(diff(previous: bad, current: bad, state: &state).isEmpty)
        #expect(state.credentialsBad["codex"] == true)
    }

    @Test func kindFallsBackFromLegacyLabels() throws {
        let cases: [(label: String, used: Double, kind: QuotaEventKind)] = [
            ("sem", 30, .week),
            ("5h", 22, .session),
            ("mês", 10, .month),
        ]
        for item in cases {
            let previous = try snapshot("""
            {"id":"claude","windows":[{"label":"\(item.label)","used_pct":100,"resets_at":1800003600}]}
            """)
            let current = try snapshot("""
            {"id":"claude","windows":[{"label":"\(item.label)","used_pct":\(item.used),"resets_at":1800003600}]}
            """)
            var state = NotifiedState()
            let event = try onlyEvent(diff(previous: previous, current: current, state: &state))
            #expect(event.kind == item.kind)
        }

        let unknownPrevious = try snapshot(#"{"id":"claude","windows":[{"label":"17m","used_pct":100}]}"#)
        let unknownCurrent = try snapshot(#"{"id":"claude","windows":[{"label":"17m","used_pct":10}]}"#)
        var unknownState = NotifiedState()
        #expect(diff(previous: unknownPrevious, current: unknownCurrent, state: &unknownState).isEmpty)
    }

    @Test func usedNilBreaksChainBothWays() throws {
        let previousAvailable = try snapshot(#"{"id":"claude","windows":[{"label":"5h","used_pct":40,"resets_at":1800003600}]}"#)
        let shell = try snapshot(#"""
        {"id":"claude","windows":[
          {"label":"5h","kind":null,"used_pct":null,"color":null,"reset":null,
           "resets_at":null,"spare_pct":null,"text":null,"hint":null,"wait":null}]}
        """#)
        let available = try snapshot(#"""
        {"id":"claude","windows":[
          {"label":"5h","kind":null,"used_pct":0.0,"spare_pct":null,"resets_at":null}]}
        """#)
        var state = NotifiedState()

        #expect(diff(previous: previousAvailable, current: shell, state: &state).isEmpty)
        #expect(diff(previous: shell, current: available, state: &state).isEmpty)

        let balanceOnly = try snapshot(#"""
        {"id":"claude","windows":[
          {"label":"5h","used_pct":null,"spare_pct":80,"reset":"2h","resets_at":1800003600}]}
        """#)
        #expect(diff(previous: previousAvailable, current: balanceOnly, state: &state).isEmpty)
        #expect(diff(previous: balanceOnly, current: available, state: &state).isEmpty)

        let staleReset = try snapshot(#"{"id":"claude","windows":[{"label":"5h","used_pct":30,"resets_at":1799999999}]}"#)
        let previouslyExhausted = try snapshot(#"{"id":"claude","windows":[{"label":"5h","used_pct":100,"resets_at":1800003600}]}"#)
        #expect(diff(previous: previouslyExhausted, current: staleReset, state: &state).isEmpty)
    }

    @Test func sessionRestoreWithLiveClaudeShape() throws {
        let previous = try snapshot(#"{"id":"claude","windows":[{"label":"5h","used_pct":100},{"label":"sem","used_pct":30}]}"#)
        let current = try snapshot(#"""
        {"id":"claude","windows":[
          {"label":"5h","kind":null,"used_pct":0.0,"spare_pct":null,"resets_at":null},
          {"label":"sem","kind":null,"used_pct":30,"spare_pct":null,"resets_at":null}]}
        """#)
        var state = NotifiedState()

        let events = diff(previous: previous, current: current, state: &state)
        let event = try onlyEvent(events, kind: .session)
        #expect(event.notificationID == "costs-session-claude")
        #expect(event.body.contains("semana: 70% sobra"))
        #expect(!events.contains { $0.kind == .week })
    }

    @Test func absentWindowReappearingFiresEvent() throws {
        let previous = try snapshot(#"{"id":"claude","windows":[{"label":"5h","used_pct":40}]}"#)
        let current = try snapshot(#"{"id":"claude","windows":[{"label":"5h","used_pct":40},{"label":"sem","used_pct":30}]}"#)
        var state = NotifiedState()

        let events = diff(previous: previous, current: current, state: &state)
        let event = try onlyEvent(events, kind: .week)
        #expect(event.notificationID == "costs-week-claude")
        #expect(event.body.contains("30%"))
        #expect(!events.contains { $0.kind == .session })
    }

    private func diff(previous: StatusSnapshot?, current: StatusSnapshot, state: inout NotifiedState) -> [QuotaEvent] {
        QuotaEvents.diff(previous: previous, current: current, state: &state, now: now)
    }

    private func snapshot(_ json: String) throws -> StatusSnapshot {
        let data = Data(json.utf8)
        let object = try JSONSerialization.jsonObject(with: data) as? [String: Any]
        let payload = object?.keys.contains("providers") == true ? json : "{\"providers\":[\(json)]}"
        return try JSONDecoder().decode(StatusSnapshot.self, from: Data(payload.utf8))
    }

    private func sessionAndWeek(sessionUsed: Double, weekUsed: Double, weekReset: Double) throws -> StatusSnapshot {
        try snapshot("""
        {"id":"claude","ok":true,"windows":[
          {"label":"5h","used_pct":\(sessionUsed),"resets_at":\(futureReset)},
          {"label":"sem","used_pct":\(weekUsed),"resets_at":\(weekReset)}]}
        """)
    }

    private func availableProvider(_ providerID: String) throws -> StatusSnapshot {
        try snapshot("""
        {"id":"\(providerID)","ok":true,"windows":[
          {"label":"5h","used_pct":22,"resets_at":1800003600},
          {"label":"sem","used_pct":30,"resets_at":1800007200}]}
        """)
    }

    private func onlyEvent(_ events: [QuotaEvent], kind: QuotaEventKind? = nil) throws -> QuotaEvent {
        #expect(events.count == 1)
        if let kind { #expect(events.first?.kind == kind) }
        return try #require(events.first)
    }

    private func event(_ events: [QuotaEvent], kind: QuotaEventKind) throws -> QuotaEvent {
        try #require(events.first { $0.kind == kind })
    }
}
