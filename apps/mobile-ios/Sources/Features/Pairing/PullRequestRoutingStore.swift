import Foundation

/// The Pull request routing section stays unmounted until a pull request feature reads the choice (coordinator ruling
/// on P15B-06): a control that saves what nothing consults would be presented as working. The PR lane flips this when
/// its screens read `DevicePullRequestRoutingStore`; it mounts the section on the Environments sheet
/// (`ConnectionsSheetModel.pullRequestRouting`) and on Settings > Machines (`SettingsPageRegistry.machinesBuilder`).
public enum PullRequestRoutingSwitch {
    public static let showsSection = false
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
    private let machines: @MainActor () async throws -> [MachineSummary]
    /// The endpoint each row showed at the last load; a save trusts that one and refuses if it moved since.
    private var shownKeys: [String: String] = [:]

    public init(defaults: UserDefaults = .standard, machines: @escaping @MainActor () async throws -> [MachineSummary]) {
        self.defaults = defaults
        self.machines = machines
    }

    /// RN `routeConnectionKey`: the route kind, id and address; a relay by its id alone.
    static func connectionKey(_ machine: MachineSummary) -> String? {
        if machine.routeKind == .penRelay { return "relay|\(machine.id)" }
        let address = machine.hostAddress.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !address.isEmpty else { return nil }
        return "\(machine.routeKind.rawValue)|\(machine.id)|\(address.lowercased())"
    }

    public func load() async throws -> [SettingsPullRequestRoutingMachine] {
        let current = try await machines()
        let entries = revoke(stored(), against: current)
        shownKeys = [:]
        return current.map { machine in
            let key = Self.connectionKey(machine)
            if let key { shownKeys[machine.id] = key }
            let permission = key.flatMap { key in entries.first { $0.connectionKey == key } }
                .flatMap { SettingsPullRequestRoutingPermission(rawValue: $0.permission) } ?? .off
            let address = machine.hostAddress.trimmingCharacters(in: .whitespacesAndNewlines)
            return SettingsPullRequestRoutingMachine(
                id: machine.id,
                label: machine.name,
                // RN `connectionCatalogDisplayUrl(entry) ?? "Saved environment"` (PullRequestRoutingSettings.tsx:80-83).
                subtitle: address.isEmpty ? "Saved environment" : address,
                permission: permission,
                canSave: key != nil
            )
        }
    }

    public func save(environmentID: String, permission: SettingsPullRequestRoutingPermission) async throws {
        guard let machine = try await machines().first(where: { $0.id == environmentID }),
              let key = Self.connectionKey(machine), shownKeys[environmentID] == key else {
            throw GoatCoreError.rpcFailure(message: "This environment has no saved address to trust.")
        }
        var entries = stored().filter { $0.environmentId != environmentID }
        if permission != .off {
            entries.append(Entry(environmentId: environmentID, connectionKey: key, permission: permission.rawValue))
        }
        defaults.set(try JSONEncoder().encode(entries), forKey: Self.defaultsKey)
    }

    public func forget(environmentID: String) {
        let entries = stored().filter { $0.environmentId != environmentID }
        if let data = try? JSONEncoder().encode(entries) { defaults.set(data, forKey: Self.defaultsKey) }
    }

    private func stored() -> [Entry] {
        guard let data = defaults.data(forKey: Self.defaultsKey) else { return [] }
        return (try? JSONDecoder().decode([Entry].self, from: data)) ?? []
    }

    /// RN revokes trust when a route changes and forgets it with the environment (`registry.ts:593-598, 875-878`). An
    /// entry whose environment now has another endpoint is dropped for good, so returning to the old address starts
    /// untrusted; an entry whose environment left a non-empty list (removed from Settings or elsewhere) goes too. An empty
    /// list (nothing loaded yet) revokes nothing.
    private func revoke(_ entries: [Entry], against machines: [MachineSummary]) -> [Entry] {
        guard !machines.isEmpty else { return entries }
        let keys = Dictionary(machines.map { ($0.id, Self.connectionKey($0)) }, uniquingKeysWith: { first, _ in first })
        let kept = entries.filter { entry in
            guard let key = keys[entry.environmentId] else { return false }
            return key == entry.connectionKey
        }
        if kept != entries, let data = try? JSONEncoder().encode(kept) { defaults.set(data, forKey: Self.defaultsKey) }
        return kept
    }
}
