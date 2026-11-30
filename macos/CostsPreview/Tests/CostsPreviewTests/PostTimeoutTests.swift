import Foundation
import Testing
import UserNotifications
@testable import CostsPreview

@Suite("Timeout do post")
struct PostTimeoutTests {
    @Test @MainActor func callbackThatNeverReturnsTimesOut() async throws {
        let (poster, cleanup) = try hangingPoster { _, _ in }
        defer { cleanup() }

        await #expect(throws: PostError.self) {
            try await poster.post(id: "costs-test", title: "Título", body: "Corpo")
        }
    }

    @Test @MainActor func lateCallbackAfterTimeoutDoesNotResumeTwice() async throws {
        var lateCompletion: (@Sendable (Error?) -> Void)?
        let (poster, cleanup) = try hangingPoster { _, completion in lateCompletion = completion }
        defer { cleanup() }

        await #expect(throws: PostError.self) {
            try await poster.post(id: "costs-test", title: "Título", body: "Corpo")
        }
        // Chegar depois do timeout não pode resumir a continuation uma segunda vez.
        let completion = try #require(lateCompletion)
        completion(nil)
        completion(LateError.failed)
    }

    @MainActor
    private func hangingPoster(
        _ add: @escaping (UNNotificationRequest, @escaping @Sendable (Error?) -> Void) -> Void
    ) throws -> (UNPoster, () -> Void) {
        let suite = "local.costs.preview.tests.\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: suite))
        var poster = UNPoster(requestAuthorization: { _ in true },
                              settingsAuthorized: { .authorized },
                              addNotification: add,
                              defaults: defaults)
        poster.postTimeout = .milliseconds(30)
        return (poster, { defaults.removePersistentDomain(forName: suite) })
    }

    private enum LateError: Error { case failed }
}
