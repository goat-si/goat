import Foundation
import Testing
@testable import GoatMobileiOSCore

@MainActor
private final class WrongProviderAuthSource: SettingsProviderAuthServing {
    let wrong = SettingsProviderAuthState(instanceID: "other", phase: "succeeded", flowID: nil, authorizationURL: nil, message: nil, methods: [], interaction: nil)
    func watch(environmentID: String, instanceID: String) async throws -> AsyncThrowingStream<SettingsProviderAuthState, any Error> {
        let wrong = wrong
        return AsyncThrowingStream { $0.yield(wrong); $0.finish() }
    }
    func logout(environmentID: String, instanceID: String) async throws {}
}

@MainActor
@Suite("Provider auth response identity")
struct SettingsProviderAuthIdentityTests {
    @Test func mismatchedProviderAuthDoesNotUpdateTheRequestedAccount() async {
        let model = SettingsProviderAccountViewModel(environmentID: "e", instanceID: "requested", auth: WrongProviderAuthSource(), canManage: { true })
        await model.watch()
        #expect(model.state == nil)
        #expect(model.authError != nil)
    }
}
