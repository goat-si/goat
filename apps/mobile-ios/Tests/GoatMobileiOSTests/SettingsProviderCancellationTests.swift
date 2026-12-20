import Foundation
import Testing
@testable import GoatMobileiOSCore

@MainActor
private final class CancelledProviderAuth: SettingsProviderAuthServing {
    let state = SettingsProviderAuthState(instanceID: "p", phase: "idle", flowID: nil, authorizationURL: nil, message: nil, methods: [], interaction: nil)
    func watch(environmentID: String, instanceID: String) async throws -> AsyncThrowingStream<SettingsProviderAuthState, any Error> {
        let state = state
        return AsyncThrowingStream { $0.yield(state); $0.finish() }
    }
    func start(environmentID: String, instanceID: String, methodID: String?) async throws -> SettingsProviderAuthState { throw CancellationError() }
    func logout(environmentID: String, instanceID: String) async throws {}
}

/// RN ignores interrupted atom commands (SettingsProviderAccountsRouteScreen.tsx:280-293).
@MainActor
@Suite("Provider interrupted actions")
struct SettingsProviderCancellationTests {
    @Test func interruptedSignInDoesNotShowAnError() async {
        let model = SettingsProviderAccountViewModel(environmentID: "e", instanceID: "p", auth: CancelledProviderAuth(), canManage: { true })
        await model.watch(); await model.chooseSignIn()
        #expect(model.errorMessage == nil)
        #expect(!model.pending)
    }
}
