import Foundation

/// Unattached clients fail honestly (apps/mobile/src/features/settings/SettingsProviderAccountsRouteScreen.tsx:225-243).
public extension GoatCoreClientProtocol {
    /// Static: a getter here must never create or resolve a client, because Settings routes register at launch,
    /// before the keychain cutover (P17A-01). A client that serves these calls overrides it with a constant.
    var canLoadProviderAccounts: Bool { false }
    func loadProviderAccounts(environmentID: String) async throws -> SettingsProviderEnvironment {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadProviderAccounts")
    }
    func subscribeProviderAuth(environmentID: String, instanceID: String) async throws -> AsyncThrowingStream<SettingsProviderAuthState, any Error> {
        throw GoatCoreError.coreBindingNotAttached(operation: "subscribeProviderAuth")
    }
    func startProviderAuth(environmentID: String, instanceID: String, methodID: String?) async throws -> SettingsProviderAuthState {
        throw GoatCoreError.coreBindingNotAttached(operation: "startProviderAuth")
    }
    func respondProviderAuth(environmentID: String, instanceID: String, flowID: String, interactionID: String, response: SettingsProviderAuthResponse) async throws -> SettingsProviderAuthState {
        throw GoatCoreError.coreBindingNotAttached(operation: "respondProviderAuth")
    }
    func completeProviderAuth(environmentID: String, instanceID: String, flowID: String, callbackURL: String) async throws -> SettingsProviderAuthState {
        throw GoatCoreError.coreBindingNotAttached(operation: "completeProviderAuth")
    }
    func cancelProviderAuth(environmentID: String, instanceID: String, flowID: String) async throws -> SettingsProviderAuthState {
        throw GoatCoreError.coreBindingNotAttached(operation: "cancelProviderAuth")
    }
    func logoutProviderAuth(environmentID: String, instanceID: String) async throws -> SettingsProviderAuthState {
        throw GoatCoreError.coreBindingNotAttached(operation: "logoutProviderAuth")
    }
    func removeProviderAuthMethod(environmentID: String, instanceID: String, methodID: String) async throws -> SettingsProviderAuthState {
        throw GoatCoreError.coreBindingNotAttached(operation: "removeProviderAuthMethod")
    }
    func mutateProviderInstance(environmentID: String, mutation: SettingsProviderInstanceMutation) async throws -> SettingsProviderEnvironment {
        throw GoatCoreError.coreBindingNotAttached(operation: "mutateProviderInstance")
    }
    func setProviderAccountAccent(environmentID: String, instanceID: String, accentColor: String?) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "setProviderAccountAccent")
    }
    func refreshProviderStatus(environmentID: String, instanceID: String, fresh: Bool, refreshModels: Bool) async throws -> SettingsProviderEnvironment {
        throw GoatCoreError.coreBindingNotAttached(operation: "refreshProviderStatus")
    }
    func subscribeProviderAccounts(environmentID: String) async throws -> AsyncThrowingStream<SettingsProviderEnvironment, any Error> {
        throw GoatCoreError.coreBindingNotAttached(operation: "subscribeProviderAccounts")
    }
}
