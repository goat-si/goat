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
    private var loadErrors: [String: String] = [:]
    private var streamErrors: [String: String] = [:]
    var errorMessage: String? { orderedIDs.compactMap { loadErrors[$0] ?? streamErrors[$0] }.first }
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
        var seen = Set<String>()
        return SettingsProviderAccountsSelection.orderEnvironments(ids, requested: requested).filter { seen.insert($0).inserted }
    }
    func updateTargets(available: [String], selected: [String]) {
        self.available = available; self.selected = selected
        streamErrors = streamErrors.filter { orderedIDs.contains($0.key) }
        loadErrors = loadErrors.filter { orderedIDs.contains($0.key) }
        environments = environments.filter { orderedIDs.contains($0.id) }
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
            let tasks = requestedIDs.map { id in
                Task { @MainActor in await self.loadEnvironment(id) }
            }
            for task in tasks { await task.value }
            if requestedIDs != orderedIDs { reloadRequested = true }
        } while reloadRequested
    }
    private func loadEnvironment(_ id: String) async {
        let revision = revisions[id, default: 0]
        do {
            let environment = try await source.load(environmentID: id)
            guard environment.id == id else { throw GoatCoreError.rpcFailure(message: "Provider response did not match this machine.") }
            guard orderedIDs.contains(id), !Task.isCancelled else { return }
            loadErrors.removeValue(forKey: id)
            if revisions[id, default: 0] == revision || !environments.contains(where: { $0.id == id }) {
                var byID = Dictionary(environments.map { ($0.id, $0) }, uniquingKeysWith: { _, latest in latest })
                byID[id] = environment
                environments = orderedIDs.compactMap { byID[$0] }
            }
        } catch {
            guard orderedIDs.contains(id), !Task.isCancelled, !(error is CancellationError) else { return }
            loadErrors[id] = SettingsProviderErrorText.message(error, fallback: GoatL10n.sourceText("Could not load provider accounts."))
        }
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
            streamErrors[environmentID] = SettingsProviderErrorText.message(error, fallback: GoatL10n.sourceText("Could not load provider accounts."))
        }
    }

}
