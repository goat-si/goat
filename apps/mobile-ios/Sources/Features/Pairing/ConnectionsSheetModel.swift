import Foundation
import Observation

/// One saved environment as the phone stores it, and why its last connection closed.
public struct ConnectionEnvironmentDetails: Equatable, Sendable {
    public var label: String
    /// The first saved direct address, empty for a machine reached only through a relay.
    public var address: String
    public var usesRelay: Bool
    /// The GOAT account names and routes this machine, so the phone does not edit it (RN isRelayManaged).
    public var isManagedByAccount: Bool
    public var failure: ConnectionFailureReport

    public init(label: String, address: String, usesRelay: Bool, isManagedByAccount: Bool, failure: ConnectionFailureReport) {
        self.label = label
        self.address = address
        self.usesRelay = usesRelay
        self.isManagedByAccount = isManagedByAccount
        self.failure = failure
    }
}

@MainActor
public protocol ConnectionsEnvironmentEditing: AnyObject {
    /// Nil for a machine this phone is not paired with, such as one its hub relays.
    func details(environmentID: String) async -> ConnectionEnvironmentDetails?
    func update(environmentID: String, label: String, address: String) async throws
}

/// RN `Connections` (`ConnectionsRouteScreen.tsx:17-84`): the paired environments in one card, one row expanded at a
/// time, with Label and address edit, the diagnosis of a failed connection, Reconnect and Remove. The sheet keeps its
/// own records so a removal drops the row from the client's success and never loads the workspace a second time.
///
/// Not ported while the client has no backing data: the enable switch and the reconnect-disabled rule (no
/// `isEnabled`, no `setEnvironmentEnabled`), the remove prompt's hub-dependents paragraph (no catalog), catalog order
/// and disabled entries, freeze notice and snapshot age. PR routing is a device preference
/// (`DevicePullRequestRoutingStore`, RN `PullRequestRoutingSettings.tsx`), shown whenever an environment is paired.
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
    public static var title: String { GoatL10n.sourceText("Environments") }

    public private(set) var phase: Phase = .loading
    public private(set) var records: [SettingsMachineRecord] = []
    /// One row open at a time (`ConnectionsRouteScreen.tsx:29-32`).
    public private(set) var expandedID: String?
    public private(set) var removePrompt: SettingsMachineRemovePrompt?
    public private(set) var actionError: String?
    /// The open row's fields. They keep what the user typed while the workspace changes underneath.
    public var labelDraft = ""
    public var addressDraft = ""
    public private(set) var editError: String?
    public private(set) var isSavingEdits = false
    private var details: (id: String, value: ConnectionEnvironmentDetails)?
    public private(set) var routingSaveAlert: SettingsNotice?
    private var routingMachines: [SettingsPullRequestRoutingMachine] = []
    private var routingExpanded: Set<String> = []
    private var routingSaving = false

    @ObservationIgnored private let client: any SettingsMachinesClienting
    @ObservationIgnored private let routing: DevicePullRequestRoutingStore?
    @ObservationIgnored private let showsRouting: Bool
    @ObservationIgnored private let editor: (any ConnectionsEnvironmentEditing)?
    @ObservationIgnored private let isPhoneOffline: @MainActor () -> Bool
    @ObservationIgnored private let onAdd: @MainActor () -> Void
    /// Runs after a successful removal so the workspace (and the next sheet) no longer lists the machine.
    @ObservationIgnored private let onRemoved: @MainActor () async -> Void

    public init(
        client: any SettingsMachinesClienting,
        routing: DevicePullRequestRoutingStore? = nil,
        showsRouting: Bool = PullRequestRoutingSwitch.showsSection,
        editor: (any ConnectionsEnvironmentEditing)? = nil,
        isPhoneOffline: @escaping @MainActor () -> Bool = { PairingNetworkMonitor.shared.isOffline() },
        onRemoved: @escaping @MainActor () async -> Void = {},
        onAdd: @escaping @MainActor () -> Void
    ) {
        self.client = client
        self.routing = routing
        self.showsRouting = showsRouting
        self.editor = editor
        self.isPhoneOffline = isPhoneOffline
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
        await refreshRouting()
    }

    /// The empty card shows only after a successful load (a failed one shows its error).
    public var showsEmpty: Bool { phase == .loaded && records.isEmpty }

    /// `useConnectHubEntryLabel.ts`: the pairing screen becomes Change hub once a machine is saved.
    public var addTitle: String { records.isEmpty ? GoatL10n.sourceText("Connect hub") : GoatL10n.sourceText("Change hub") }

    public func add() { onAdd() }

    public func toggle(_ id: String) {
        expandedID = expandedID == id ? nil : id
        details = nil
        editError = nil
        labelDraft = records.first { $0.id == expandedID }?.label ?? ""
        addressDraft = ""
    }

    // MARK: - Label, address and diagnosis (RN ConnectionEnvironmentRow.tsx:78-140,241-300)

    private var expandedRecord: SettingsMachineRecord? { records.first { $0.id == expandedID } }
    private var expandedDetails: ConnectionEnvironmentDetails? { details?.id == expandedID ? details?.value : nil }

    /// Changes when the open row has to be read again.
    public var detailsKey: String? { expandedRecord.map { "\($0.id) \($0.status.rawValue)" } }

    /// Reads the open row's saved fields and last failure. Typed text stays.
    public func loadDetails() async {
        guard let id = expandedID, let editor else { return }
        let loaded = await editor.details(environmentID: id)
        guard expandedID == id, !Task.isCancelled else { return }
        let previous = expandedDetails
        details = loaded.map { (id, $0) }
        guard let loaded else { return }
        if previous == nil || labelDraft == previous?.label { labelDraft = loaded.label }
        if previous == nil || addressDraft == previous?.address { addressDraft = loaded.address }
    }

    public var canEditExpanded: Bool { expandedDetails?.isManagedByAccount == false }
    public var managedNote: String? {
        expandedDetails?.isManagedByAccount == true ? GoatL10n.sourceText("Managed by your GOAT account. Its name and routes update automatically.") : nil
    }

    public var canSaveEdits: Bool {
        guard canEditExpanded, !isSavingEdits, let saved = expandedDetails else { return false }
        return Self.trimmed(labelDraft) != saved.label || Self.trimmed(addressDraft) != saved.address
    }

    /// Saves the open row and closes it. A refused change keeps the row open with the reason.
    public func saveEdits() async {
        guard canSaveEdits, let id = expandedID, let editor else { return }
        let label = Self.trimmed(labelDraft)
        guard !label.isEmpty else {
            editError = GoatL10n.sourceText("Environment label cannot be empty.")
            return
        }
        isSavingEdits = true
        editError = nil
        defer { isSavingEdits = false }
        do {
            try await editor.update(environmentID: id, label: label, address: Self.trimmed(addressDraft))
        } catch {
            if expandedID == id { editError = SettingsHostErrorText.message(error) }
            return
        }
        if let index = records.firstIndex(where: { $0.id == id }) { records[index].label = label }
        if expandedID == id { toggle(id) }
    }

    /// Why the open row is not connected, nil while it is.
    public var diagnosis: ConnectionDiagnosis? {
        guard let record = expandedRecord, let saved = expandedDetails else { return nil }
        return ConnectionDiagnosis.diagnose(
            host: record.label, status: record.status, failure: saved.failure, usesRelay: saved.usesRelay,
            address: saved.address.isEmpty ? nil : saved.address, isPhoneOffline: isPhoneOffline(),
            appVersion: Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String
        )
    }

    private static func trimmed(_ text: String) -> String { text.trimmingCharacters(in: .whitespacesAndNewlines) }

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
        prompt.message = GoatL10n.sourceText("Forget \(record.label) and its cached threads on this device.")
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
            // RN forgets the routing trust with the environment (registry.ts:877).
            routing?.forget(environmentID: id)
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

    // MARK: - Pull request routing (RN `PullRequestRoutingSettings.tsx:21-124`)

    /// Reloads the routing rows for the paired machines; the view calls it when they change.
    /// Runs even when `records` is empty once loaded so removing the last environment revokes stored trust.
    public func refreshRouting() async {
        guard let routing, phase == .loaded else {
            routingMachines = []
            return
        }
        routingMachines = (try? await routing.load()) ?? []
    }

    /// Hidden with no environment (RN returns null for an empty catalog, `PullRequestRoutingSettings.tsx:30`).
    public var pullRequestRouting: SettingsPullRequestRoutingPresentation? {
        guard showsRouting, !routingMachines.isEmpty, !records.isEmpty else { return nil }
        let rows = routingMachines.map { machine in
            SettingsPullRequestRoutingRow(
                id: machine.id,
                label: machine.label,
                subtitle: machine.subtitle,
                valueLabel: machine.permission.label,
                expanded: routingExpanded.contains(machine.id),
                accessibilityLabel: GoatL10n.sourceText("\(machine.label) pull request routing"),
                options: SettingsPullRequestRoutingPermission.allCases.map { permission in
                    SettingsPullRequestRoutingOption(
                        id: permission, label: permission.label, detail: permission.detail,
                        selected: permission == machine.permission, enabled: machine.canSave && !routingSaving
                    )
                }
            )
        }
        return SettingsPullRequestRoutingPresentation(
            title: SettingsMachineCopy.routingTitle, rows: rows, footer: SettingsMachineCopy.routingFooter
        )
    }

    /// One row open at a time (RN `expanded === environmentId`).
    public func toggleRouting(_ id: String) {
        routingExpanded = routingExpanded.contains(id) ? [] : [id]
    }

    public func selectRouting(environmentID: String, permission: SettingsPullRequestRoutingPermission) async {
        guard let routing, !routingSaving,
              let index = routingMachines.firstIndex(where: { $0.id == environmentID }), routingMachines[index].canSave else { return }
        routingSaving = true
        defer { routingSaving = false }
        do {
            try await routing.save(environmentID: environmentID, permission: permission)
            routingMachines[index].permission = permission
        } catch {
            routingSaveAlert = SettingsNotice(title: SettingsMachineCopy.routingSaveTitle, message: SettingsMachineCopy.routingSaveMessage)
        }
    }

    public func dismissRoutingAlert() { routingSaveAlert = nil }
}

/// A typed direct address in the form the phone transport dials, `ip:port` or `name.tailnet.ts.net:port`.
public enum ConnectionAddress {
    public static var invalid: String {
        GoatL10n.sourceText("Enter a local or Tailscale IP address, such as 192.168.1.4:47021, or a full Tailscale name ending in .ts.net.")
    }

    /// Nil for anything the transport would not dial. A missing port is the host's own (goat2-pen-node direct.rs:36-41).
    public static func normalize(_ raw: String, defaultPort: UInt16) -> String? {
        var text = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        if text.lowercased().hasPrefix("ws://") { text = String(text.dropFirst(5)) }
        var host = text
        var port = defaultPort
        if text.hasPrefix("[") {
            guard let close = text.firstIndex(of: "]") else { return nil }
            host = String(text[text.index(after: text.startIndex)..<close])
            let rest = text[text.index(after: close)...]
            if !rest.isEmpty {
                guard rest.first == ":", let value = parsePort(rest.dropFirst()) else { return nil }
                port = value
            }
        } else if text.count(where: { $0 == ":" }) == 1, let colon = text.firstIndex(of: ":") {
            guard let value = parsePort(text[text.index(after: colon)...]) else { return nil }
            host = String(text[..<colon])
            port = value
        }
        if let name = TailnetHost.magicDNSName(host) { return "\(name):\(port)" }
        guard TailnetHost.isDialable(host) else { return nil }
        return host.contains(":") ? "[\(host.lowercased())]:\(port)" : "\(host):\(port)"
    }

    private static func parsePort(_ text: Substring) -> UInt16? {
        guard !text.isEmpty, text.allSatisfy({ $0.isASCII && $0.isNumber }), let value = UInt16(text), value > 0 else { return nil }
        return value
    }
}

@MainActor
public final class LiveConnectionsEnvironmentEditor: ConnectionsEnvironmentEditing {
    private let client: any GoatCoreClientProtocol

    public init(client: any GoatCoreClientProtocol) { self.client = client }

    public func details(environmentID: String) async -> ConnectionEnvironmentDetails? {
        guard let live = try? await mobileLiveClient(client) else { return nil }
        return live.savedEnvironmentDetails(environmentID)
    }

    public func update(environmentID: String, label: String, address: String) async throws {
        try await mobileLiveClient(client).updateSavedEnvironment(environmentID, label: label, address: address)
    }
}

extension LiveGoatCoreClient {
    func savedEnvironmentDetails(_ environmentID: String) -> ConnectionEnvironmentDetails? {
        let (saved, generation, attempts) = lock.withLock {
            (pairedMachines[environmentID], socketGenerationByEnv[environmentID] ?? 0, reconnectAttemptByEnv[environmentID] ?? 0)
        }
        guard let saved else { return nil }
        let closed = lastClosedSocket(environmentID, newest: generation)
        return ConnectionEnvironmentDetails(
            label: saved.displayName, address: saved.direct.first ?? "", usesRelay: !saved.relays.isEmpty,
            isManagedByAccount: saved.phoneKeyRef?.hasPrefix("goat.native.cloud.identity.") == true,
            failure: ConnectionFailureReport(
                closeCode: closed?.closeCode, refusalReason: closed?.refusalReason, error: closed?.error ?? closed?.closeReason,
                attempts: attempts
            )
        )
    }

    /// A retry opens a new socket before it has a result, so this looks back a few generations.
    private func lastClosedSocket(_ environmentID: String, newest: UInt64) -> NativeManagedSocketInfo? {
        guard newest > 0, let sockets = bridge as? any NativeShellStoreR18ABridge else { return nil }
        for generation in stride(from: newest, through: newest > 3 ? newest - 3 : 1, by: -1) {
            // The id LiveGoatCoreClientPairing.openSocketRequest gives the socket.
            if let info = try? sockets.managedSocketInfo(socketID: "pen-\(environmentID)-\(generation)"), info.closeCode != nil { return info }
        }
        return nil
    }

    /// Renames a paired machine and replaces its first direct address. Keys, relays and other addresses stay, so a
    /// wrong address can never reach another machine. A new address is dialed at once.
    func updateSavedEnvironment(_ environmentID: String, label: String, address: String) async throws {
        let addressChanged: Bool = try lock.withLock {
            guard let saved = pairedMachines[environmentID] else {
                throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("This environment is no longer saved on this device."))
            }
            var direct = saved.direct
            if address != (direct.first ?? "") {
                if !direct.isEmpty { direct.removeFirst() }
                if address.isEmpty {
                    guard !saved.relays.isEmpty || !direct.isEmpty else {
                        throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("This environment has no relay, so it needs an address."))
                    }
                } else {
                    let port: UInt16 = identity.penChannel == .dev ? 47022 : 47021
                    guard let next = ConnectionAddress.normalize(address, defaultPort: port) else {
                        throw GoatCoreError.rpcFailure(message: ConnectionAddress.invalid)
                    }
                    direct.removeAll { $0 == next }
                    direct.insert(next, at: 0)
                }
            }
            let changed = direct != saved.direct
            let route = direct.isEmpty
                ? ConnectionRouteKind.penRelay.rawValue
                : MachineDeviceOverridesSnapshot.empty.inferredRouteKindRaw(for: direct, fallbackRaw: ConnectionRouteKind.directLAN.rawValue)
            pairedMachines[environmentID] = PersistedPairedMachineRecord(
                environmentID: saved.environmentID, nodeID: saved.nodeID, displayName: label, remoteNoisePubB64: saved.remoteNoisePubB64,
                relays: saved.relays, direct: direct,
                hostAddress: changed ? (direct.first ?? saved.relays.first ?? "") : saved.hostAddress,
                routeKindRaw: changed ? route : saved.routeKindRaw, phoneKeyRef: saved.phoneKeyRef
            )
            invalidateOfflineShellSummaryLocked()
            workspaceStateGeneration &+= 1
            return changed
        }
        persistMachinesSnapshot()
        notifyWorkspaceChangedCoalesced(urgent: true)
        // The change is saved whether or not the machine answers now.
        if addressChanged { _ = try? await reconnectMachine(id: environmentID) }
    }
}
