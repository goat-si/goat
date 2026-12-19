import Foundation

/// Settings > Provider accounts, gated like #6766: the capability reads false until the keychain cutover completes, and
/// every call waits for the cutover before it touches the underlying client (P17A-01).
extension CutoverGatedGoatCoreClient {
    // MARK: - Provider Accounts (Settings lane)
    public var canLoadProviderAccounts: Bool {
        cutoverGate.allowsClientStartupSync ? underlying.canLoadProviderAccounts : false
    }
    public func loadProviderAccounts(environmentID: String) async throws -> SettingsProviderEnvironment {
        try await ensureCutoverAllowed(operation: "loading provider accounts"); return try await underlying.loadProviderAccounts(environmentID: environmentID) }
    public func subscribeProviderAuth(environmentID: String, instanceID: String) async throws -> AsyncThrowingStream<SettingsProviderAuthState, any Error> {
        try await ensureCutoverAllowed(operation: "watching provider sign-in"); return try await underlying.subscribeProviderAuth(environmentID: environmentID, instanceID: instanceID) }
    public func startProviderAuth(environmentID: String, instanceID: String, methodID: String?) async throws -> SettingsProviderAuthState {
        try await ensureCutoverAllowed(operation: "starting provider sign-in"); return try await underlying.startProviderAuth(environmentID: environmentID, instanceID: instanceID, methodID: methodID) }
    public func respondProviderAuth(environmentID: String, instanceID: String, flowID: String, interactionID: String, response: SettingsProviderAuthResponse) async throws -> SettingsProviderAuthState {
        try await ensureCutoverAllowed(operation: "responding to provider sign-in"); return try await underlying.respondProviderAuth(environmentID: environmentID, instanceID: instanceID, flowID: flowID, interactionID: interactionID, response: response) }
    public func completeProviderAuth(environmentID: String, instanceID: String, flowID: String, callbackURL: String) async throws -> SettingsProviderAuthState {
        try await ensureCutoverAllowed(operation: "completing provider sign-in"); return try await underlying.completeProviderAuth(environmentID: environmentID, instanceID: instanceID, flowID: flowID, callbackURL: callbackURL) }
    public func cancelProviderAuth(environmentID: String, instanceID: String, flowID: String) async throws -> SettingsProviderAuthState {
        try await ensureCutoverAllowed(operation: "cancelling provider sign-in"); return try await underlying.cancelProviderAuth(environmentID: environmentID, instanceID: instanceID, flowID: flowID) }
    public func logoutProviderAuth(environmentID: String, instanceID: String) async throws -> SettingsProviderAuthState {
        try await ensureCutoverAllowed(operation: "signing out provider"); return try await underlying.logoutProviderAuth(environmentID: environmentID, instanceID: instanceID) }
    public func removeProviderAuthMethod(environmentID: String, instanceID: String, methodID: String) async throws -> SettingsProviderAuthState {
        try await ensureCutoverAllowed(operation: "removing provider sign-in"); return try await underlying.removeProviderAuthMethod(environmentID: environmentID, instanceID: instanceID, methodID: methodID) }
    public func mutateProviderInstance(environmentID: String, mutation: SettingsProviderInstanceMutation) async throws -> SettingsProviderEnvironment {
        try await ensureCutoverAllowed(operation: "updating provider account"); return try await underlying.mutateProviderInstance(environmentID: environmentID, mutation: mutation) }
    public func refreshProviderStatus(environmentID: String, instanceID: String, fresh: Bool, refreshModels: Bool) async throws -> SettingsProviderEnvironment {
        try await ensureCutoverAllowed(operation: "refreshing provider status"); return try await underlying.refreshProviderStatus(environmentID: environmentID, instanceID: instanceID, fresh: fresh, refreshModels: refreshModels) }
    public func subscribeProviderAccounts(environmentID: String) async throws -> AsyncThrowingStream<SettingsProviderEnvironment, any Error> {
        try await ensureCutoverAllowed(operation: "watching provider accounts"); return try await underlying.subscribeProviderAccounts(environmentID: environmentID) }
}
