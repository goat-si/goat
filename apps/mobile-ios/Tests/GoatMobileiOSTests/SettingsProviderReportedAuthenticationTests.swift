import Foundation
import Testing
@testable import GoatMobileiOSCore

@MainActor
private final class ProviderStatusSpy: SettingsProviderAuthServing {
    let state: SettingsProviderAuthState
    init(_ state: SettingsProviderAuthState) { self.state = state }
    func watch(environmentID: String, instanceID: String) async throws -> AsyncThrowingStream<SettingsProviderAuthState, any Error> {
        let value = state
        return AsyncThrowingStream { $0.yield(value); $0.finish() }
    }
    func logout(environmentID: String, instanceID: String) async throws {}
}

/// Server-reported auth wins unless its status is unknown (SettingsProviderAccountsRouteScreen.tsx:253-260).
@MainActor
@Suite("Provider reported authentication")
struct SettingsProviderReportedAuthenticationTests {
    @Test func succeededFlowDoesNotOverrideKnownUnauthenticatedStatus() async {
        let state = SettingsProviderAuthState(instanceID: "p", phase: "succeeded", flowID: nil, authorizationURL: nil, message: nil, methods: [], interaction: nil)
        let model = SettingsProviderAccountViewModel(environmentID: "e", instanceID: "p", auth: ProviderStatusSpy(state), canManage: { true })
        await model.watch()
        #expect(!model.signedIn(status: "unauthenticated"))
        #expect(model.signedIn(status: "unknown"))
    }
}
