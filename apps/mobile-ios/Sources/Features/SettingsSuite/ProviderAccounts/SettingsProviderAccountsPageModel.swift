import Foundation
import Observation

@MainActor
protocol SettingsProviderEnvironmentServing {
    func load(environmentID: String) async throws -> SettingsProviderEnvironment
    func watch(environmentID: String) async throws -> AsyncThrowingStream<SettingsProviderEnvironment, any Error>
}

extension SettingsProviderEnvironmentServing {
    func watch(environmentID: String) async throws -> AsyncThrowingStream<SettingsProviderEnvironment, any Error> {
        throw GoatCoreError.coreBindingNotAttached(operation: "subscribeProviderAccounts")
    }
}

@MainActor
struct SettingsProviderEnvironmentClient: SettingsProviderEnvironmentServing {
    let client: any GoatCoreClientProtocol
    func load(environmentID: String) async throws -> SettingsProviderEnvironment {
        try await client.loadProviderAccounts(environmentID: environmentID)
    }
    func watch(environmentID: String) async throws -> AsyncThrowingStream<SettingsProviderEnvironment, any Error> {
        try await client.subscribeProviderAccounts(environmentID: environmentID)
    }
}

/// Environment ordering and permissions from SettingsProviderAccountsRouteScreen.tsx:62-113,143-155.
@Observable
@MainActor
final class SettingsProviderAccountsPageModel {
    private(set) var available: [String]
    private(set) var selected: [String]
    let requested: String?
    private(set) var environments: [SettingsProviderEnvironment] = []
    private var loadError: String?
    private var streamErrors: [String: String] = [:]
    var errorMessage: String? { loadError ?? orderedIDs.compactMap { streamErrors[$0] }.first }
    private(set) var loading = false
    private var reloadRequested = false
    private var revisions: [String: Int] = [:]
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
    func updateTargets(available: [String], selected: [String]) {
        self.available = available; self.selected = selected
        streamErrors = streamErrors.filter { orderedIDs.contains($0.key) }
    }
    func canManage(environmentID: String) -> Bool {
        environments.first { $0.id == environmentID }?.canManageProviders == true
    }
    func load() async {
        if loading { reloadRequested = true; return }
        loading = true
        defer { loading = false }
        repeat {
            reloadRequested = false
            let requestedIDs = orderedIDs
            var loaded: [(id: String, revision: Int, value: SettingsProviderEnvironment)] = []
            var failure: String?
            for id in requestedIDs {
                do {
                    let revision = revisions[id, default: 0]
                    let environment = try await source.load(environmentID: id)
                    guard environment.id == id else { throw GoatCoreError.rpcFailure(message: "Provider response did not match this machine.") }
                    loaded.append((id: id, revision: revision, value: environment))
                }
                catch { failure = SettingsProviderErrorText.message(error, fallback: "Could not load provider accounts.") }
            }
            if requestedIDs == orderedIDs && !reloadRequested {
                let previous = environments
                environments = loaded.map { item in
                    if revisions[item.id, default: 0] != item.revision,
                       let newer = previous.first(where: { $0.id == item.id }) { return newer }
                    return item.value
                }
                loadError = failure
            } else { reloadRequested = true }
        } while reloadRequested
    }
    /// The stream must deliver the current snapshot first, then subsequent changes.
    func watch(environmentID: String) async {
        do {
            let stream = try await source.watch(environmentID: environmentID)
            for try await update in stream {
                guard update.id == environmentID else { throw GoatCoreError.rpcFailure(message: "Provider response did not match this machine.") }
                guard orderedIDs.contains(environmentID) else { continue }
                streamErrors.removeValue(forKey: environmentID)
                revisions[environmentID, default: 0] += 1
                if let index = environments.firstIndex(where: { $0.id == environmentID }) {
                    environments[index] = update
                }
            }
        } catch {
            guard !Task.isCancelled, !(error is CancellationError) else { return }
            guard orderedIDs.contains(environmentID) else { return }
            streamErrors[environmentID] = SettingsProviderErrorText.message(error, fallback: "Could not load provider accounts.")
        }
    }

}
