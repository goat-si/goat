import Foundation

/// Asks one computer to check all its providers and their models again (`refresh_providers`). The new state arrives as a
/// `providers` frame.
protocol SettingsProvidersRefreshing: Sendable {
    func refreshAllProviders(environmentID: String) async throws
}

extension LiveGoatCoreClient: SettingsProvidersRefreshing {
    func refreshAllProviders(environmentID: String) async throws {
        _ = try await performCanonicalRPC(
            environmentID: environmentID, method: "refresh_providers",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["refreshModels": true]), clientRequestID: UUID().uuidString
        )
    }
}

extension PreviewGoatCoreClient: SettingsProvidersRefreshing {
    func refreshAllProviders(environmentID: String) async throws {
        _ = try await loadProviderAccounts(environmentID: environmentID)
    }
}
