import Foundation

/// Controls mounting the Pull request routing section on the Environments sheet (`ConnectionsSheetModel.pullRequestRouting`)
/// and on Settings > Machines (`SettingsPageRegistry.machinesBuilder`).
///
/// Native PR screens read `DevicePullRequestRoutingStore` via `PullRequestRoutingClient`, so the section mounts whenever
/// the active client supports verified PR routing (`PreviewGoatCoreClient` today, and `LiveGoatCoreClient` automatically
/// once M3-INT attaches live PR V2 and host routing identity RPCs). Unbacked clients stay unmounted (`showsSection == false`).
public enum PullRequestRoutingSwitch {
    public static let showsSection = false

    public static func showsSection(for client: any GoatCoreClientProtocol) -> Bool {
        (client as? any PullRequestRoutingVerifying)?.supportsPullRequestRoutingVerification == true
    }
}

/// The pull request routing choice per environment, kept on this device (RN `pullRequestRoutingPermissions.ts`). Trust
/// belongs to the saved endpoint: the key is the route and address, so a changed address revokes it (`:23-38`); a
/// relay is keyed by its id; a machine with no endpoint cannot be trusted and stays Off (`:79-87`). Removal forgets
/// the environment (`registry.ts:877`). The Settings Machines page and the Environments sheet read this one store.
@MainActor
public final class DevicePullRequestRoutingStore: SettingsPullRequestRoutingServing {
    struct Entry: Codable, Equatable {
        var environmentId: String
        var connectionKey: String
        var permission: String
    }

    static let defaultsKey = "goat.pullRequestRouting.v1"

    private let defaults: UserDefaults
    private let loadedMachines: @MainActor () async throws -> [MachineSummary]?
    /// The endpoint each row showed at the last load; a save trusts that one and refuses if it moved since.
    private var shownKeys: [String: String] = [:]

    public init(defaults: UserDefaults = .standard, machines: @escaping @MainActor () async throws -> [MachineSummary]) {
        self.defaults = defaults
        self.loadedMachines = { try await machines() }
    }

    /// Distinguishes an unloaded workspace (`nil`, revokes nothing) from a loaded empty list (`[]`, last
    /// environment removed, which revokes every stored routing entry).
    public init(defaults: UserDefaults = .standard, loadedMachines: @escaping @MainActor () async throws -> [MachineSummary]?) {
        self.defaults = defaults
        self.loadedMachines = loadedMachines
    }

    /// RN `routeConnectionKey`: the route kind, id and address; a relay by its id alone.
    static func connectionKey(_ machine: MachineSummary) -> String? {
        if machine.routeKind == .penRelay { return "relay|\(machine.id)" }
        let address = machine.hostAddress.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !address.isEmpty else { return nil }
        return "\(machine.routeKind.rawValue)|\(machine.id)|\(address.lowercased())"
    }

    /// Reconciles stored trust against currently loaded machines and returns each machine with its effective permission.
    /// Returns `nil` while the machine catalog has not loaded yet.
    public func routingSnapshot() async throws -> [(machine: MachineSummary, permission: SettingsPullRequestRoutingPermission)]? {
        guard let current = try await loadedMachines() else { return nil }
        let entries = revoke(stored(), against: current)
        return current.map { machine in
            (machine, Self.permission(for: machine, in: entries))
        }
    }

    public func load() async throws -> [SettingsPullRequestRoutingMachine] {
        guard let current = try await loadedMachines() else {
            shownKeys = [:]
            return []
        }
        let entries = revoke(stored(), against: current)
        shownKeys = [:]
        return current.map { machine in
            let key = Self.connectionKey(machine)
            if let key { shownKeys[machine.id] = key }
            let permission = Self.permission(for: machine, in: entries)
            let address = machine.hostAddress.trimmingCharacters(in: .whitespacesAndNewlines)
            return SettingsPullRequestRoutingMachine(
                id: machine.id,
                label: machine.name,
                // RN `connectionCatalogDisplayUrl(entry) ?? "Saved environment"` (PullRequestRoutingSettings.tsx:80-83).
                subtitle: address.isEmpty ? GoatL10n.sourceText("Saved environment") : address,
                permission: permission,
                canSave: key != nil
            )
        }
    }

    public func save(environmentID: String, permission: SettingsPullRequestRoutingPermission) async throws {
        guard let current = try await loadedMachines(),
              let machine = current.first(where: { $0.id == environmentID }),
              let key = Self.connectionKey(machine), shownKeys[environmentID] == key else {
            throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("This environment has no saved address to trust."))
        }
        var entries = stored().filter { $0.environmentId != environmentID }
        if permission != .off {
            entries.append(Entry(environmentId: environmentID, connectionKey: key, permission: permission.rawValue))
        }
        defaults.set(try JSONEncoder().encode(entries), forKey: Self.defaultsKey)
    }

    /// Immediately forgets stored routing trust for one environment (RN `registry.ts:877`), so removing and
    /// re-pairing the same machine between loads always starts untrusted.
    public static func forget(environmentID: String, defaults: UserDefaults = .standard) {
        guard let data = defaults.data(forKey: defaultsKey),
              let current = try? JSONDecoder().decode([Entry].self, from: data),
              current.contains(where: { $0.environmentId == environmentID }) else { return }
        let kept = current.filter { $0.environmentId != environmentID }
        if let encoded = try? JSONEncoder().encode(kept) { defaults.set(encoded, forKey: defaultsKey) }
    }

    public func forget(environmentID: String) {
        shownKeys.removeValue(forKey: environmentID)
        Self.forget(environmentID: environmentID, defaults: defaults)
    }

    private func stored() -> [Entry] {
        guard let data = defaults.data(forKey: Self.defaultsKey) else { return [] }
        return (try? JSONDecoder().decode([Entry].self, from: data)) ?? []
    }

    private static func permission(for machine: MachineSummary, in entries: [Entry]) -> SettingsPullRequestRoutingPermission {
        guard let key = connectionKey(machine) else { return .off }
        return entries.first { $0.connectionKey == key }
            .flatMap { SettingsPullRequestRoutingPermission(rawValue: $0.permission) } ?? .off
    }

    /// RN revokes trust when a route changes and forgets it with the environment (`registry.ts:593-598, 875-878`). An
    /// entry whose environment now has another endpoint is dropped for good, so returning to the old address starts
    /// untrusted; an entry whose environment left the loaded list (including removing the last environment) goes too.
    private func revoke(_ entries: [Entry], against machines: [MachineSummary]) -> [Entry] {
        let keys = Dictionary(machines.map { ($0.id, Self.connectionKey($0)) }, uniquingKeysWith: { first, _ in first })
        let kept = entries.filter { entry in
            guard let key = keys[entry.environmentId] else { return false }
            return key == entry.connectionKey
        }
        if kept != entries, let data = try? JSONEncoder().encode(kept) { defaults.set(data, forKey: Self.defaultsKey) }
        return kept
    }
}
