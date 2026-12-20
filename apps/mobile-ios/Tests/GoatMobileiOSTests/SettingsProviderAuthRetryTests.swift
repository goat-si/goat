import Foundation
import Testing
@testable import GoatMobileiOSCore

@MainActor
private final class RetryAuthSource: SettingsProviderAuthServing {
    var attempts = 0
    func logout(environmentID: String, instanceID: String) async throws {}
    func watch(environmentID: String, instanceID: String) async throws -> AsyncThrowingStream<SettingsProviderAuthState, any Error> {
        attempts += 1
        if attempts == 1 { throw GoatCoreError.rpcFailure(message: "offline") }
        let state = SettingsProviderAuthState(instanceID: instanceID, phase: "idle", flowID: nil, authorizationURL: nil, message: nil, methods: [], interaction: nil)
        return AsyncThrowingStream { $0.yield(state); $0.finish() }
    }
}

@MainActor
@Suite("Provider account auth retry")
struct SettingsProviderAuthRetryTests {
    @Test func failedSubscriptionCanRecover() async throws {
        let source = RetryAuthSource()
        let model = SettingsProviderAccountViewModel(environmentID: "e", instanceID: "p", auth: source, canManage: { true })
        await model.watch()
        #expect(model.authError != nil)
        await model.watch()
        #expect(model.authError == nil)
        #expect(model.state?.phase == "idle")
        #expect(source.attempts == 2)
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        let view = try String(contentsOf: root.appendingPathComponent("Sources/Features/SettingsSuite/ProviderAccounts/SettingsProviderAccountAuthView.swift"), encoding: .utf8)
        let hasRetry = view.contains(".task(id: authRetryGeneration)") && view.contains("authRetryGeneration += 1")
        #expect(hasRetry, "The account must offer a retry that restarts its auth subscription")
    }
}
