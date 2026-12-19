import Foundation
import Observation

/// Environment detail (SettingsEnvironmentDetailRouteScreen.tsx:68-400).
/// GOAT version, providers, Computer Use, routes, and direct connection stay hidden:
/// they need host config this client does not return (the RN blocks render only when that data exists,
/// SettingsEnvironmentDetailRouteScreen.tsx:375-409 and EnvironmentRoutesSection.tsx:90).
@Observable
@MainActor
public final class SettingsMachineDetailViewModel {
    public let environmentID: String
    public private(set) var connectionExpanded = false
    public private(set) var removePrompt: SettingsMachineRemovePrompt?
    public private(set) var actionError: String?

    @ObservationIgnored private let client: any SettingsMachinesClienting
    private var loaded = false
    private var records: [SettingsMachineRecord] = []

    public init(environmentID: String, client: any SettingsMachinesClienting) {
        self.environmentID = environmentID
        self.client = client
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
    public var showsRoutes: Bool { false }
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
