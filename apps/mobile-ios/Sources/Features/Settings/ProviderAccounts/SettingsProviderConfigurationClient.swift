import Foundation

@MainActor
protocol SettingsProviderConfigurationServing {
    func load(environmentID: String) async throws -> SettingsProviderEnvironment
    func mutate(environmentID: String, mutation: SettingsProviderInstanceMutation) async throws -> SettingsProviderEnvironment
    func refresh(environmentID: String, instanceID: String) async throws -> SettingsProviderEnvironment
    func setAccent(environmentID: String, instanceID: String, accentColor: String?) async throws
}

extension SettingsProviderConfigurationServing {
    func setAccent(environmentID: String, instanceID: String, accentColor: String?) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "setProviderAccountAccent")
    }
}

@MainActor
struct SettingsProviderConfigurationClient: SettingsProviderConfigurationServing {
    let client: any GoatCoreClientProtocol
    func load(environmentID: String) async throws -> SettingsProviderEnvironment {
        try await client.loadProviderAccounts(environmentID: environmentID)
    }
    func mutate(environmentID: String, mutation: SettingsProviderInstanceMutation) async throws -> SettingsProviderEnvironment {
        try await client.mutateProviderInstance(environmentID: environmentID, mutation: mutation)
    }
    func refresh(environmentID: String, instanceID: String) async throws -> SettingsProviderEnvironment {
        try await client.refreshProviderStatus(environmentID: environmentID, instanceID: instanceID, fresh: true, refreshModels: true)
    }
    func setAccent(environmentID: String, instanceID: String, accentColor: String?) async throws {
        try await client.setProviderAccountAccent(environmentID: environmentID, instanceID: instanceID, accentColor: accentColor)
    }
}
