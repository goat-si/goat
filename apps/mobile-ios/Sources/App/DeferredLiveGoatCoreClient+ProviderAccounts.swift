import Foundation

/// Synchronous route discovery must never start the live client or open its databases.
extension DeferredLiveGoatCoreClient {
    var canLoadProviderAccounts: Bool {
        resolvedClientIfReady()?.canLoadProviderAccounts ?? false
    }

    func loadProviderAccounts(environmentID: String) async throws -> SettingsProviderEnvironment {
        try await resolveForPenPairing().loadProviderAccounts(environmentID: environmentID)
    }

    func subscribeProviderAuth(environmentID: String, instanceID: String) async throws -> AsyncThrowingStream<SettingsProviderAuthState, any Error> {
        try await resolveForPenPairing().subscribeProviderAuth(environmentID: environmentID, instanceID: instanceID)
    }

    func startProviderAuth(environmentID: String, instanceID: String, methodID: String?) async throws -> SettingsProviderAuthState {
        try await resolveForPenPairing().startProviderAuth(environmentID: environmentID, instanceID: instanceID, methodID: methodID)
    }

    func respondProviderAuth(environmentID: String, instanceID: String, flowID: String, interactionID: String, response: SettingsProviderAuthResponse) async throws -> SettingsProviderAuthState {
        try await resolveForPenPairing().respondProviderAuth(environmentID: environmentID, instanceID: instanceID, flowID: flowID, interactionID: interactionID, response: response)
    }

    func completeProviderAuth(environmentID: String, instanceID: String, flowID: String, callbackURL: String) async throws -> SettingsProviderAuthState {
        try await resolveForPenPairing().completeProviderAuth(environmentID: environmentID, instanceID: instanceID, flowID: flowID, callbackURL: callbackURL)
    }

    func cancelProviderAuth(environmentID: String, instanceID: String, flowID: String) async throws -> SettingsProviderAuthState {
        try await resolveForPenPairing().cancelProviderAuth(environmentID: environmentID, instanceID: instanceID, flowID: flowID)
    }

    func logoutProviderAuth(environmentID: String, instanceID: String) async throws -> SettingsProviderAuthState {
        try await resolveForPenPairing().logoutProviderAuth(environmentID: environmentID, instanceID: instanceID)
    }

    func removeProviderAuthMethod(environmentID: String, instanceID: String, methodID: String) async throws -> SettingsProviderAuthState {
        try await resolveForPenPairing().removeProviderAuthMethod(environmentID: environmentID, instanceID: instanceID, methodID: methodID)
    }

    func mutateProviderInstance(environmentID: String, mutation: SettingsProviderInstanceMutation) async throws -> SettingsProviderEnvironment {
        try await resolveForPenPairing().mutateProviderInstance(environmentID: environmentID, mutation: mutation)
    }

    func refreshProviderStatus(environmentID: String, instanceID: String, fresh: Bool, refreshModels: Bool) async throws -> SettingsProviderEnvironment {
        try await resolveForPenPairing().refreshProviderStatus(environmentID: environmentID, instanceID: instanceID, fresh: fresh, refreshModels: refreshModels)
    }

    func subscribeProviderAccounts(environmentID: String) async throws -> AsyncThrowingStream<SettingsProviderEnvironment, any Error> {
        try await resolveForPenPairing().subscribeProviderAccounts(environmentID: environmentID)
    }
}
