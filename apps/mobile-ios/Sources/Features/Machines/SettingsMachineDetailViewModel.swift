import Foundation
import Observation

/// Environment detail (SettingsEnvironmentDetailRouteScreen.tsx:68-400).
/// GOAT version, providers, Computer Use and direct connection stay hidden: they need host config this client
/// does not return (the RN blocks render only when that data exists, SettingsEnvironmentDetailRouteScreen.tsx:375-409).
/// Routes lists the one saved route the client reports, with Add route (EnvironmentRoutesSection.tsx:131-239).
@Observable
@MainActor
public final class SettingsMachineDetailViewModel {
    public let environmentID: String
    public private(set) var connectionExpanded = false
    public private(set) var removePrompt: SettingsMachineRemovePrompt?
    public private(set) var actionError: String?

    @ObservationIgnored private let client: any SettingsMachinesClienting
    @ObservationIgnored private let canOpen: @MainActor (SettingsRouteName) -> Bool
    @ObservationIgnored private let onOpen: @MainActor (SettingsRouteRequest) -> Void
    @ObservationIgnored private let onRemoved: @MainActor (String) -> Void
    private var loaded = false
    private var records: [SettingsMachineRecord] = []

    public init(
        environmentID: String,
        client: any SettingsMachinesClienting,
        canOpen: @escaping @MainActor (SettingsRouteName) -> Bool = { _ in false },
        onOpen: @escaping @MainActor (SettingsRouteRequest) -> Void = { _ in },
        onRemoved: @escaping @MainActor (String) -> Void = { DevicePullRequestRoutingStore.forget(environmentID: $0) }
    ) {
        self.environmentID = environmentID
        self.client = client
        self.canOpen = canOpen
        self.onOpen = onOpen
        self.onRemoved = onRemoved
    }

    public func load() async {
        do {
            records = try await client.loadMachines()
            loaded = true
        } catch {
            records = []
            loaded = false
            actionError = SettingsHostErrorText.message(error)
        }
    }

    private var machine: SettingsMachineRecord? { records.first { $0.id == environmentID } }

    public var isMissing: Bool { loaded && machine == nil }
    public var missingCopy: String { SettingsMachineCopy.missing }
    public var title: String { machine?.label ?? SettingsRouteName.settingsEnvironmentDetail.title }
    public var showsGoatVersion: Bool { false }
    public var showsProviders: Bool { false }
    public var showsComputerUse: Bool { false }
    public var showsRoutes: Bool { machine != nil }

    /// Saved routes (EnvironmentRoutesSection.tsx RouteRow). The client reports one route per machine; it is
    /// "In use" while the machine is connected. Edit and per-route Remove need more than one route (RN :146, :226).
    /// The "Your permissions" disclosure needs the session's scopes, which the client does not expose.
    public var routes: [SettingsMachineRouteRow] {
        guard let machine, let kind = machine.routeKind else { return [] }
        return [SettingsMachineRouteRow(kind: kind, hostAddress: machine.hostAddress, inUse: machine.isOnline)]
    }

    /// Add route opens Add Environment for this machine (SettingsEnvironmentDetailRouteScreen.tsx:364-369).
    public var showsAddRoute: Bool { machine != nil && canOpen(.settingsEnvironmentNew) }
    public var addRouteTitle: String { "Add route" }

    public func addRoute() {
        guard showsAddRoute else { return }
        onOpen(SettingsRouteRequest(.settingsEnvironmentNew, params: ["routeFor": environmentID]))
    }
    public var showsDirectConnection: Bool { false }

    public var connection: SettingsMachineRowModel? {
        guard let machine else { return nil }
        let hubID = records.first?.id
        return SettingsMachineRowModel(
            id: machine.id,
            label: machine.label,
            address: machine.hostAddress,
            statusText: machine.statusText,
            showsHubBadge: records.count >= 2 && machine.id == hubID,
            accessibilityLabel: connectionExpanded ? "Collapse details for \(machine.label)" : "Expand details for \(machine.label)"
        )
    }

    public var hubRole: SettingsHubRolePresentation? {
        guard let machine else { return nil }
        return SettingsHubRoleDerivation.presentation(machine: machine, machines: records)
    }

    /// Shown when the machine is not connected (SettingsEnvironmentDetailRouteScreen.tsx:380-382).
    /// The permission sentence at :384-391 needs a session this client does not expose, so it stays hidden.
    public var manageNote: String? {
        guard let machine, !machine.isOnline else { return nil }
        return SettingsMachineCopy.manageWhenDisconnected
    }

    public var showsReconnect: Bool { connectionExpanded && machine != nil }
    public var showsRemove: Bool { connectionExpanded && machine != nil }
    public var reconnectTitle: String { "Reconnect environment" }
    public var removeAccessibility: String { "Remove environment" }

    public func toggleConnection() { connectionExpanded.toggle() }

    public func requestRemove() {
        guard let machine else { return }
        removePrompt = SettingsMachineRemoval.prompt(for: machine)
    }

    public func cancelRemove() { removePrompt = nil }

    public func confirmRemove() async {
        guard let id = removePrompt?.machineID else { return }
        removePrompt = nil
        do {
            try await client.removeMachine(id: id)
            records.removeAll { $0.id == id }
            onRemoved(id)
        } catch {
            actionError = SettingsHostErrorText.message(error)
        }
    }

    public func reconnect() async {
        do {
            let updated = try await client.reconnectMachine(id: environmentID)
            if let index = records.firstIndex(where: { $0.id == environmentID }) {
                records[index] = updated
            } else {
                records.append(updated)
            }
        } catch {
            actionError = SettingsHostErrorText.message(error)
        }
    }
}

/// One saved route (packages/goat2-client/runtime/connection/routes.ts connectionRouteLabel / connectionRouteKind,
/// EnvironmentRoutesSection.tsx ROUTE_ICONS).
public struct SettingsMachineRouteRow: Identifiable, Equatable, Sendable {
    public let label: String
    public let symbol: String
    public let address: String?
    public let inUse: Bool
    public var id: String { label + (address ?? "") }

    public init(kind: ConnectionRouteKind, hostAddress: String, inUse: Bool) {
        switch kind {
        case .directLAN:
            label = "LAN"
            symbol = "wifi"
            address = hostAddress.isEmpty ? nil : hostAddress
        case .tailscaleDirect:
            label = "Tailscale"
            symbol = "point.3.connected.trianglepath.dotted"
            address = hostAddress.isEmpty ? nil : hostAddress
        case .penRelay:
            // A GOAT 2 phone's Pen route has no host name or address (routes.ts:203-205, 239-245).
            label = "Pen"
            symbol = "globe"
            address = nil
        }
        self.inUse = inUse
    }

    public var accessibilityLabel: String {
        ([label, address, inUse ? "In use" : nil, "Route 1 of 1"] as [String?]).compactMap { $0 }.joined(separator: ", ")
    }
}
