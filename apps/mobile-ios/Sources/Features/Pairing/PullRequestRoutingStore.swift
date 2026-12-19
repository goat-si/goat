import Foundation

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
        let entries = stored()
        return try await machines().map { machine in
            let key = Self.connectionKey(machine)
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
              let key = Self.connectionKey(machine) else {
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
}

