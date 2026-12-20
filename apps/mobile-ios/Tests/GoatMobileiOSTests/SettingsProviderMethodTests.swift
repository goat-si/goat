import Foundation
import Testing
@testable import GoatMobileiOSCore

@MainActor
private final class ProviderMethodSpy: SettingsProviderAuthServing {
    var removed: [String] = []
    var cancelled: [String] = []
    let initial: SettingsProviderAuthState
    init(_ initial: SettingsProviderAuthState) { self.initial = initial }
    func watch(environmentID: String, instanceID: String) async throws -> AsyncThrowingStream<SettingsProviderAuthState, any Error> {
        let state = initial
        return AsyncThrowingStream { $0.yield(state); $0.finish() }
    }
    func logout(environmentID: String, instanceID: String) async throws {}
    func cancel(environmentID: String, instanceID: String, flowID: String) async throws -> SettingsProviderAuthState {
        cancelled.append(flowID); return initial
    }
    func removeMethod(environmentID: String, instanceID: String, methodID: String) async throws -> SettingsProviderAuthState {
        removed.append(methodID); return initial
    }
}

@MainActor
@Suite("Provider sign-in method permissions")
struct SettingsProviderMethodTests {
    @Test func removalRequiresPermissionAndARemovableMethod() async {
        let state = SettingsProviderAuthState(instanceID: "p", phase: "idle", flowID: nil, authorizationURL: nil, message: nil,
            methods: [.init(id: "ok", name: "Incomplete", canRemove: true), .init(id: "kept", name: "Kept", canRemove: false)], interaction: nil)
        let client = ProviderMethodSpy(state)
        let denied = SettingsProviderAccountViewModel(environmentID: "e", instanceID: "p", auth: client, canManage: { true }, canRemoveMethod: { false })
        await denied.watch(); await denied.removeMethod("ok")
        #expect(client.removed.isEmpty)
        let allowed = SettingsProviderAccountViewModel(environmentID: "e", instanceID: "p", auth: client, canManage: { true }, canRemoveMethod: { true })
        await allowed.watch(); await allowed.removeMethod("kept"); await allowed.removeMethod("ok")
        #expect(client.removed == ["ok"])
    }
    @Test func cancelUsesCurrentFlow() async {
        let state = SettingsProviderAuthState(instanceID: "p", phase: "waiting", flowID: "flow", authorizationURL: nil, message: nil, methods: [], interaction: nil)
        let client = ProviderMethodSpy(state)
        let model = SettingsProviderAccountViewModel(environmentID: "e", instanceID: "p", auth: client, canManage: { true })
        await model.watch(); await model.cancelSignIn()
        #expect(client.cancelled == ["flow"])
    }
    @Test func permissionGrantTakesEffectWithoutRecreatingThePage() async {
        let state = SettingsProviderAuthState(instanceID: "p", phase: "idle", flowID: nil, authorizationURL: nil, message: nil,
            methods: [.init(id: "ok", name: "Incomplete", canRemove: true)], interaction: nil)
        let client = ProviderMethodSpy(state)
        let model = SettingsProviderAccountViewModel(environmentID: "e", instanceID: "p", auth: client,
                                                     canManage: { true }, canRemoveMethod: { false })
        await model.watch()
        model.updatePermission(true, canRemove: true)
        await model.removeMethod("ok")
        #expect(client.removed == ["ok"])
    }

}
