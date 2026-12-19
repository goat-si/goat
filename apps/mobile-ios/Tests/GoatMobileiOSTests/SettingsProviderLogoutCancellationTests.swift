import Foundation
import Testing
@testable import GoatMobileiOSCore

@MainActor
private final class CancelledProviderLogout: SettingsProviderAuthServing {
    func logout(environmentID: String, instanceID: String) async throws { throw CancellationError() }
}

@MainActor
@Suite("Provider interrupted sign-out")
struct SettingsProviderLogoutCancellationTests {
    @Test func interruptedLogoutDoesNotShowAnError() async {
        let model = SettingsProviderAccountViewModel(environmentID: "e", instanceID: "p", auth: CancelledProviderLogout(), canManage: { true })
        model.requestSignOut(); await model.confirmSignOut()
        #expect(model.errorMessage == nil)
        #expect(!model.pending)
    }
}
