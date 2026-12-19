import Foundation
import Observation

@MainActor
protocol SettingsProviderEnvironmentServing {
    func load(environmentID: String) async throws -> SettingsProviderEnvironment
}

@MainActor
struct SettingsProviderEnvironmentClient: SettingsProviderEnvironmentServing {
    let client: any GoatCoreClientProtocol
    func load(environmentID: String) async throws -> SettingsProviderEnvironment {
        try await client.loadProviderAccounts(environmentID: environmentID)
    }
}

/// Environment ordering and permissions from SettingsProviderAccountsRouteScreen.tsx:62-113,143-155.
@Observable
@MainActor
final class SettingsProviderAccountsPageModel {
    let available: [String]
    let selected: [String]
    let requested: String?
    private(set) var environments: [SettingsProviderEnvironment] = []
    private(set) var errorMessage: String?
    private(set) var loading = false
    @ObservationIgnored private let source: any SettingsProviderEnvironmentServing
    init(available: [String], selected: [String], requested: String?, source: any SettingsProviderEnvironmentServing) {
        self.available = available; self.selected = selected; self.requested = requested; self.source = source
    }
    var environmentMissing: Bool { requested.map { !available.contains($0) } ?? false }
    var orderedIDs: [String] {
        var ids = selected.filter { available.contains($0) }
        if let requested, available.contains(requested), !ids.contains(requested) { ids.insert(requested, at: 0) }
        return SettingsProviderAccountsSelection.orderEnvironments(ids, requested: requested)
    }
    func canManage(environmentID: String) -> Bool {
        environments.first { $0.id == environmentID }?.canManageProviders == true
    }
    func load() async {
        guard !loading else { return }
        loading = true
        errorMessage = nil
        defer { loading = false }
        var loaded: [SettingsProviderEnvironment] = []
        for id in orderedIDs {
            do { loaded.append(try await source.load(environmentID: id)) }
            catch { errorMessage = SettingsHostErrorText.message(error) }
        }
        environments = loaded
    }
}
