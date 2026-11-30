import Foundation
import Testing
@testable import CostsPreview

@Suite("Execução do binário")
struct RunnerTests {
    private let sh = URL(fileURLWithPath: "/bin/sh")

    /// Regressão: ler o pipe só no terminationHandler trava em saída maior que o
    /// buffer de 64 KB — o filho fica bloqueado na escrita até o watchdog matar.
    @Test func outputLargerThanThePipeBufferDoesNotHang() async throws {
        let data = try await ProcessCommandRunner().run(
            executableURL: sh,
            arguments: ["-c", "head -c 300000 /dev/zero | tr '\\0' x"],
            timeout: .seconds(5)
        )
        #expect(data.count == 300_000)
    }

    @Test func failureCarriesStderr() async throws {
        do {
            _ = try await ProcessCommandRunner().run(
                executableURL: sh, arguments: ["-c", "echo quebrou >&2; exit 3"], timeout: .seconds(5)
            )
            Issue.record("deveria ter falhado")
        } catch let error as LoaderError {
            guard case .commandFailed(let message) = error else {
                Issue.record("erro inesperado: \(error)")
                return
            }
            #expect(message == "quebrou")
        }
    }

    @Test func hungCommandTimesOut() async throws {
        do {
            _ = try await ProcessCommandRunner().run(
                executableURL: sh, arguments: ["-c", "sleep 30"], timeout: .milliseconds(200)
            )
            Issue.record("deveria ter dado timeout")
        } catch let error as LoaderError {
            guard case .timeout = error else {
                Issue.record("erro inesperado: \(error)")
                return
            }
        }
    }
}
