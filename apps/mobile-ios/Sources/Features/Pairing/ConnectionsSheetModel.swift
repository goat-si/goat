import Foundation
import Observation

/// RN `Connections` (`ConnectionsRouteScreen.tsx:17-84`): the paired environments in one card, one row expanded at a
/// time, with Reconnect and Remove. The sheet keeps its own records so a removal drops the row from the client's
/// success and never loads the workspace a second time.
///
/// Not ported while the client has no backing data: the enable switch and the reconnect-disabled rule (no
/// `isEnabled`, no `setEnvironmentEnabled`), Label/URL edit and Save (no `updateEnvironment`), relay rows (no
/// `isRelayManaged`), the remove prompt's hub-dependents paragraph (no catalog), catalog order and disabled entries,
/// the row's diagnosis, trace id, freeze notice and snapshot age, and PR routing (no live routing service).
@Observable
@MainActor
public final class ConnectionsSheetModel {
    public enum Phase: Equatable, Sendable {
        case loading
        case loaded
        case failed(String)
    }

    /// `LocalEnvironmentList.tsx:40-44`.
    public static let emptyLines = ["No environments connected yet.", "Tap + to pair a machine."]
    public static let title = "Environments"

    public private(set) var phase: Phase = .loading
    public private(set) var records: [SettingsMachineRecord] = []
    /// One row open at a time (`ConnectionsRouteScreen.tsx:29-32`).
    public private(set) var expandedID: String?
    public private(set) var removePrompt: SettingsMachineRemovePrompt?
    public private(set) var actionError: String?

    @ObservationIgnored private let client: any SettingsMachinesClienting
    @ObservationIgnored private let onAdd: @MainActor () -> Void
    /// Runs after a successful removal so the workspace (and the next sheet) no longer lists the machine.
    @ObservationIgnored private let onRemoved: @MainActor () async -> Void

    public init(
        client: any SettingsMachinesClienting,
        onRemoved: @escaping @MainActor () async -> Void = {},
        onAdd: @escaping @MainActor () -> Void
    ) {
        self.client = client
        self.onRemoved = onRemoved
        self.onAdd = onAdd
    }

    public func load() async {
        if case .failed = phase { phase = .loading }
        do {
            records = try await client.loadMachines()
            phase = .loaded
        } catch {
            records = []
            phase = .failed(SettingsHostErrorText.message(error))
        }
    }

    /// The empty card shows only after a successful load (a failed one shows its error).
    public var showsEmpty: Bool { phase == .loaded && records.isEmpty }

    /// `useConnectHubEntryLabel.ts`: the pairing screen becomes Change hub once a machine is saved.
    public var addTitle: String { records.isEmpty ? "Connect hub" : "Change hub" }

    public func add() { onAdd() }

    public func toggle(_ id: String) {
        expandedID = expandedID == id ? nil : id
    }

    public func reconnect(_ id: String) async {
        do {
            let updated = try await client.reconnectMachine(id: id)
            if let index = records.firstIndex(where: { $0.id == id }) { records[index] = updated }
        } catch {
            actionError = SettingsHostErrorText.message(error)
        }
    }

    /// RN's confirm (`use-remote-environment-registry.ts:236-240`) up to its first sentence: "Switch it off instead to
    /// keep it saved." names the enable switch, which this sheet cannot offer until the client has one.
    public func requestRemove(_ id: String) {
        guard let record = records.first(where: { $0.id == id }) else { return }
        var prompt = SettingsMachineRemoval.prompt(for: record)
        prompt.message = "Forget \(record.label) and its cached threads on this device."
        removePrompt = prompt
    }

    public func cancelRemove() { removePrompt = nil }

    /// Removes after the confirm. Success drops the row and closes it; failure keeps both and shows the error.
    public func confirmRemove() async {
        guard let id = removePrompt?.machineID else { return }
        removePrompt = nil
        do {
            try await client.removeMachine(id: id)
            records.removeAll { $0.id == id }
            if expandedID == id { expandedID = nil }
            await onRemoved()
        } catch {
            actionError = SettingsHostErrorText.message(error)
        }
    }

    public func dismissError() { actionError = nil }

    /// The workspace's machines (what `loadMachines` reads), adopted whenever they change: a machine paired through +
    /// appears and a status change shows without another load. An open row closes when its machine leaves.
    public func adopt(_ machines: [MachineSummary]) {
        records = machines.map(SettingsMachineRecord.init(summary:))
        phase = .loaded
        if let expandedID, !records.contains(where: { $0.id == expandedID }) { self.expandedID = nil }
    }
}
