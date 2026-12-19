import Foundation

@MainActor
struct SettingsProviderAuthClient: SettingsProviderAuthServing {
    let client: any GoatCoreClientProtocol
    func logout(environmentID: String, instanceID: String) async throws {
        _ = try await client.logoutProviderAuth(environmentID: environmentID, instanceID: instanceID)
    }
}
