import Foundation

@MainActor
struct SettingsProviderAuthClient: SettingsProviderAuthServing {
    let client: any GoatCoreClientProtocol
    func watch(environmentID: String, instanceID: String) async throws -> AsyncThrowingStream<SettingsProviderAuthState, any Error> {
        try await client.subscribeProviderAuth(environmentID: environmentID, instanceID: instanceID)
    }
    func start(environmentID: String, instanceID: String, methodID: String?) async throws -> SettingsProviderAuthState {
        try await client.startProviderAuth(environmentID: environmentID, instanceID: instanceID, methodID: methodID)
    }
    func respond(environmentID: String, instanceID: String, flowID: String, interactionID: String, response: SettingsProviderAuthResponse) async throws -> SettingsProviderAuthState {
        try await client.respondProviderAuth(environmentID: environmentID, instanceID: instanceID, flowID: flowID, interactionID: interactionID, response: response)
    }
    func complete(environmentID: String, instanceID: String, flowID: String, callbackURL: String) async throws -> SettingsProviderAuthState {
        try await client.completeProviderAuth(environmentID: environmentID, instanceID: instanceID, flowID: flowID, callbackURL: callbackURL)
    }
    func cancel(environmentID: String, instanceID: String, flowID: String) async throws -> SettingsProviderAuthState {
        try await client.cancelProviderAuth(environmentID: environmentID, instanceID: instanceID, flowID: flowID)
    }
    func logout(environmentID: String, instanceID: String) async throws {
        let state = try await client.logoutProviderAuth(environmentID: environmentID, instanceID: instanceID)
        guard state.instanceID == instanceID else { throw GoatCoreError.rpcFailure(message: "Provider sign-in response did not match this account.") }
    }
    func removeMethod(environmentID: String, instanceID: String, methodID: String) async throws -> SettingsProviderAuthState {
        try await client.removeProviderAuthMethod(environmentID: environmentID, instanceID: instanceID, methodID: methodID)
    }
}
