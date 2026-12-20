import Foundation
import Testing
@testable import GoatMobileiOSCore

@MainActor
private final class ProviderAuthSpy: SettingsProviderAuthServing {
    var logouts: [(String, String)] = []
    var shouldFail = false
    func logout(environmentID: String, instanceID: String) async throws {
        if shouldFail { throw GoatCoreError.rpcFailure(message: "offline") }
        logouts.append((environmentID, instanceID))
    }
}

/// RN SettingsProviderAccountsRouteScreen.tsx:492-515.
@MainActor
@Suite("Provider account sign-out")
struct SettingsProviderAccountViewModelTests {
    @Test func logoutRequiresConfirmationAndTargetsSelectedEnvironment() async {
        let client = ProviderAuthSpy()
        let model = SettingsProviderAccountViewModel(environmentID: "vps", instanceID: "codex", auth: client, canManage: { true })
        model.requestSignOut()
        #expect(model.signOutConfirmationPresented)
        #expect(client.logouts.isEmpty)
        await model.confirmSignOut()
        #expect(client.logouts.map { $0.0 } == ["vps"])
        #expect(client.logouts.map { $0.1 } == ["codex"])
        #expect(!model.signOutConfirmationPresented)
    }
    @Test func cancellationDoesNotSignOut() async {
        let client = ProviderAuthSpy()
        let model = SettingsProviderAccountViewModel(environmentID: "vps", instanceID: "codex", auth: client, canManage: { true })
        model.requestSignOut()
        model.cancelSignOut()
        await model.confirmSignOut()
        #expect(client.logouts.isEmpty)
    }
    @Test func failedLogoutSurfacesError() async {
        let client = ProviderAuthSpy()
        client.shouldFail = true
        let model = SettingsProviderAccountViewModel(environmentID: "vps", instanceID: "codex", auth: client, canManage: { true })
        model.requestSignOut()
        await model.confirmSignOut()
        #expect(model.errorMessage != nil)
    }
    @Test func deniedActionNeverCallsHost() async {
        let client = ProviderAuthSpy()
        let model = SettingsProviderAccountViewModel(environmentID: "vps", instanceID: "codex", auth: client, canManage: { false })
        model.requestSignOut()
        #expect(!model.signOutConfirmationPresented)
        await model.confirmSignOut()
        #expect(client.logouts.isEmpty)
    }

}
