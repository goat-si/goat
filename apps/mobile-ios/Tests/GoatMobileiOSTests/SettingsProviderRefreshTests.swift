import Foundation
import Testing
@testable import GoatMobileiOSCore

@MainActor
private final class ProviderRefreshSpy: SettingsProviderAuthServing {
    let initial = SettingsProviderAuthState(instanceID: "p", phase: "idle", flowID: nil, authorizationURL: nil, message: nil, methods: [], interaction: nil)
    func watch(environmentID: String, instanceID: String) async throws -> AsyncThrowingStream<SettingsProviderAuthState, any Error> {
        let state = initial
        return AsyncThrowingStream { $0.yield(state); $0.finish() }
    }
    func start(environmentID: String, instanceID: String, methodID: String?) async throws -> SettingsProviderAuthState {
        .init(instanceID: instanceID, phase: "waiting", flowID: "f", authorizationURL: nil, message: "Waiting", methods: [], interaction: nil)
    }
    func logout(environmentID: String, instanceID: String) async throws {}
}

@MainActor
@Suite("Provider sign-in refresh")
struct SettingsProviderRefreshTests {
    @Test func startingAnActiveFlowDoesNotRefreshThePage() async {
        var refreshes = 0
        let model = SettingsProviderAccountViewModel(environmentID: "e", instanceID: "p", auth: ProviderRefreshSpy(),
                                                     canManage: { true }, onChange: { refreshes += 1 })
        await model.watch(); await model.chooseSignIn()
        #expect(model.state?.phase == "waiting")
        #expect(refreshes == 0)
    }
}
