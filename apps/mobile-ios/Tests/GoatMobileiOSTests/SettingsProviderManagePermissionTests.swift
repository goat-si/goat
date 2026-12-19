import Foundation
import Testing
@testable import GoatMobileiOSCore

@MainActor
private final class ProviderManageSpy: SettingsProviderAuthServing {
    var starts = 0
    let state = SettingsProviderAuthState(instanceID: "p", phase: "idle", flowID: nil, authorizationURL: nil, message: nil, methods: [], interaction: nil)
    func watch(environmentID: String, instanceID: String) async throws -> AsyncThrowingStream<SettingsProviderAuthState, any Error> {
        let state = state
        return AsyncThrowingStream { $0.yield(state); $0.finish() }
    }
    func start(environmentID: String, instanceID: String, methodID: String?) async throws -> SettingsProviderAuthState { starts += 1; return state }
    func logout(environmentID: String, instanceID: String) async throws {}
}

@MainActor
@Suite("Provider manage permission changes")
struct SettingsProviderManagePermissionTests {
    @Test func newlyGrantedPermissionCanStartSignIn() async {
        let client = ProviderManageSpy()
        let model = SettingsProviderAccountViewModel(environmentID: "e", instanceID: "p", auth: client, canManage: { false })
        await model.watch(); model.updatePermission(true, canRemove: false)
        await model.chooseSignIn()
        #expect(client.starts == 1)
    }
}
