import Foundation

/// Settings > Provider accounts, gated like #6766: the capability reads false until the keychain cutover completes, and
/// every call waits for the cutover before it touches the underlying client (P17A-01).
extension CutoverGatedGoatCoreClient {
    // MARK: - Provider Accounts (Settings lane)
    public var canLoadProviderAccounts: Bool {
        cutoverGate.allowsClientStartupSync ? underlying.canLoadProviderAccounts : false
    }

    public func loadProviderAccounts(environmentID: String) async throws -> SettingsProviderEnvironment {
        try await gated("loading provider accounts") { client in
            try await client.loadProviderAccounts(environmentID: environmentID)
        }
    }

    public func subscribeProviderAuth(environmentID: String, instanceID: String) async throws -> AsyncThrowingStream<SettingsProviderAuthState, any Error> {
        try await gated("watching provider sign-in") { client in
            try await client.subscribeProviderAuth(environmentID: environmentID, instanceID: instanceID)
        }
    }

    public func startProviderAuth(environmentID: String, instanceID: String, methodID: String?) async throws -> SettingsProviderAuthState {
        try await gated("starting provider sign-in") { client in
            try await client.startProviderAuth(environmentID: environmentID, instanceID: instanceID, methodID: methodID)
        }
    }

    public func respondProviderAuth(environmentID: String, instanceID: String, flowID: String, interactionID: String, response: SettingsProviderAuthResponse) async throws -> SettingsProviderAuthState {
        try await gated("responding to provider sign-in") { client in
            try await client.respondProviderAuth(environmentID: environmentID, instanceID: instanceID, flowID: flowID, interactionID: interactionID, response: response)
        }
    }

    public func completeProviderAuth(environmentID: String, instanceID: String, flowID: String, callbackURL: String) async throws -> SettingsProviderAuthState {
        try await gated("completing provider sign-in") { client in
            try await client.completeProviderAuth(environmentID: environmentID, instanceID: instanceID, flowID: flowID, callbackURL: callbackURL)
        }
    }

    public func cancelProviderAuth(environmentID: String, instanceID: String, flowID: String) async throws -> SettingsProviderAuthState {
        try await gated("cancelling provider sign-in") { client in
            try await client.cancelProviderAuth(environmentID: environmentID, instanceID: instanceID, flowID: flowID)
        }
    }

    public func logoutProviderAuth(environmentID: String, instanceID: String) async throws -> SettingsProviderAuthState {
        try await gated("signing out provider") { client in
            try await client.logoutProviderAuth(environmentID: environmentID, instanceID: instanceID)
        }
    }

    public func removeProviderAuthMethod(environmentID: String, instanceID: String, methodID: String) async throws -> SettingsProviderAuthState {
        try await gated("removing provider sign-in") { client in
            try await client.removeProviderAuthMethod(environmentID: environmentID, instanceID: instanceID, methodID: methodID)
        }
    }

    public func mutateProviderInstance(environmentID: String, mutation: SettingsProviderInstanceMutation) async throws -> SettingsProviderEnvironment {
        try await gated("updating provider account") { client in
            try await client.mutateProviderInstance(environmentID: environmentID, mutation: mutation)
        }
    }

    public func refreshProviderStatus(environmentID: String, instanceID: String, fresh: Bool, refreshModels: Bool) async throws -> SettingsProviderEnvironment {
        try await gated("refreshing provider status") { client in
            try await client.refreshProviderStatus(environmentID: environmentID, instanceID: instanceID, fresh: fresh, refreshModels: refreshModels)
        }
    }

    public func subscribeProviderAccounts(environmentID: String) async throws -> AsyncThrowingStream<SettingsProviderEnvironment, any Error> {
        try await gated("watching provider accounts") { client in
            try await client.subscribeProviderAccounts(environmentID: environmentID)
        }
    }
}
