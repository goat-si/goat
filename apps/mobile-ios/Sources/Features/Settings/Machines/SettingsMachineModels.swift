import Foundation

/// Host direct-connection listener mode (RN DirectConnectionView.tsx:180-221).
public enum SettingsDirectMode: String, CaseIterable, Equatable, Sendable, Identifiable {
    case off
    case tailnet
    case lanAndTailnet = "lan_tailnet"

    public var id: String { rawValue }

    public var label: String {
        switch self {
        case .off: GoatL10n.sourceText("Off (relay only)")
        case .tailnet: GoatL10n.sourceText("Tailnet direct")
        case .lanAndTailnet: GoatL10n.sourceText("LAN + Tailnet")
        }
    }
}

public struct SettingsDirectAddressEntry: Identifiable, Equatable, Sendable {
    public var id: String
    public var address: String
    public var subtitle: String
    public var isUserAdded: Bool

    public init(id: String? = nil, address: String, subtitle: String, isUserAdded: Bool) {
        self.id = id ?? address
        self.address = address
        self.subtitle = subtitle
        self.isUserAdded = isUserAdded
    }

    static let addedOnPhone = " · Added on this phone"

    /// The line under the address. One added on this phone is saved with its English line.
    func displaySubtitle(locale: Locale? = nil) -> String {
        guard subtitle.hasSuffix(Self.addedOnPhone) else { return subtitle }
        let kind = String(subtitle.dropLast(Self.addedOnPhone.count))
        return GoatL10n.sourceText("\(kind) · Added on this phone", locale: locale)
    }
}

public struct SettingsDirectConnectionInfo: Equatable, Sendable {
    public var symbol: String
    public var title: String
    public var detail: String
    public var zeroDirectExplanation: String?
    public var causeCode: String?
    public var activePathLabel: String
    public var relaysSummary: String?
    public var canTryDirect: Bool
    public var directMode: SettingsDirectMode?
    public var directModeNotes: [String]
    public var directModeUnavailableText: String?
    public var directAddresses: [SettingsDirectAddressEntry]

    public init(
        symbol: String = "cloud",
        title: String,
        detail: String,
        zeroDirectExplanation: String? = nil,
        causeCode: String? = nil,
        activePathLabel: String,
        relaysSummary: String? = nil,
        canTryDirect: Bool = true,
        directMode: SettingsDirectMode? = nil,
        directModeNotes: [String] = [],
        directModeUnavailableText: String? = nil,
        directAddresses: [SettingsDirectAddressEntry] = []
    ) {
        self.symbol = symbol
        self.title = title
        self.detail = detail
        self.zeroDirectExplanation = zeroDirectExplanation
        self.causeCode = causeCode
        self.activePathLabel = activePathLabel
        self.relaysSummary = relaysSummary
        self.canTryDirect = canTryDirect
        self.directMode = directMode
        self.directModeNotes = directModeNotes
        self.directModeUnavailableText = directModeUnavailableText
        self.directAddresses = directAddresses
    }
}

public struct SettingsComputerUseReadinessInfo: Equatable, Sendable {
    public var summary: String
    public var steps: [String]
    public var error: String?

    public init(summary: String, steps: [String] = [], error: String? = nil) {
        self.summary = summary
        self.steps = steps
        self.error = error
    }
}

/// A paired machine for the Machines page, mapped from MachineSummary.
/// ConnectionEnvironmentRow shows the label, address, and status
/// (apps/mobile/src/features/connection/ConnectionEnvironmentRow.tsx:155-199).
public struct SettingsMachineRecord: Identifiable, Equatable, Sendable {
    public var id: String
    public var label: String
    public var hostAddress: String
    public var status: MachineConnectionStatus
    /// The saved route the client reports (one per machine today).
    public var routeKind: ConnectionRouteKind?
    /// Whether this saved environment is enabled on the phone (RN ConnectionEnvironmentRow toggle).
    public var enabled: Bool
    /// True for GOAT Connect relay-managed environments (hides Hub role).
    public var isRelayManaged: Bool
    /// Direct connection diagnostics & host direct mode (RN DirectConnectionSection / DirectConnectionView).
    public var directConnection: SettingsDirectConnectionInfo?
    /// Computer Use readiness details when reported by the host.
    public var computerUse: SettingsComputerUseReadinessInfo?
    /// Optional granted/not-granted session permission summary for the Routes disclosure.
    public var permissionScopes: [SettingsMachinePermissionScope]

    public init(
        id: String,
        label: String,
        hostAddress: String = "",
        status: MachineConnectionStatus,
        routeKind: ConnectionRouteKind? = nil,
        enabled: Bool = true,
        isRelayManaged: Bool = false,
        directConnection: SettingsDirectConnectionInfo? = nil,
        computerUse: SettingsComputerUseReadinessInfo? = nil,
        permissionScopes: [SettingsMachinePermissionScope] = []
    ) {
        self.id = id
        self.label = label
        self.hostAddress = hostAddress
        self.status = status
        self.routeKind = routeKind
        self.enabled = enabled
        self.isRelayManaged = isRelayManaged
        self.directConnection = directConnection
        self.computerUse = computerUse
        self.permissionScopes = permissionScopes
    }

    /// Online and degraded count as connected, matching SettingsHubMachine.init(summary:).
    /// Auth expired is the connection error the hub already flags.
    public init(summary: MachineSummary) {
        self.init(id: summary.id, label: summary.name, hostAddress: summary.hostAddress, status: summary.status, routeKind: summary.routeKind)
    }

    public var isOnline: Bool { status == .online || status == .degraded }

    /// SF Symbol for the machine form factor (RN EnvironmentMachineSymbol).
    public var machineSymbol: String {
        if SettingsSleepProne.matches(label) { return "laptopcomputer" }
        let lower = label.lowercased()
        if lower.contains("linux") || lower.contains("server") || lower.contains("cloud") { return "server.rack" }
        return "desktopcomputer"
    }

    /// connectionStatusText (packages/client-runtime/src/connection/presentation.ts:193-214).
    /// Degraded has no RN phase; the hub treats it as connected, so the row says Connected.
    public var statusText: String {
        switch status {
        case .online, .degraded: GoatL10n.sourceText("Connected")
        case .connecting: GoatL10n.sourceText("Connecting...")
        case .offline: GoatL10n.sourceText("Offline")
        case .authExpired: GoatL10n.sourceText("Connection failed")
        }
    }
}

public struct SettingsMachinePermissionScope: Identifiable, Equatable, Sendable {
    public var id: String
    public var label: String
    public var granted: Bool

    public init(id: String? = nil, label: String, granted: Bool) {
        self.id = id ?? label
        self.label = label
        self.granted = granted
    }
}

public struct SettingsMachineRowModel: Identifiable, Equatable, Sendable {
    public var id: String
    public var label: String
    public var address: String
    public var statusText: String
    public var showsHubBadge: Bool
    public var accessibilityLabel: String
    public var machineSymbol: String
    public var enabled: Bool
    /// Draws the green dot. The status words follow the app's language and say nothing to the code.
    public var isConnected: Bool

    public init(
        id: String,
        label: String,
        address: String,
        statusText: String,
        showsHubBadge: Bool,
        accessibilityLabel: String,
        machineSymbol: String = "desktopcomputer",
        enabled: Bool = true,
        isConnected: Bool = false
    ) {
        self.isConnected = isConnected
        self.id = id
        self.label = label
        self.address = address
        self.statusText = statusText
        self.showsHubBadge = showsHubBadge
        self.accessibilityLabel = accessibilityLabel
        self.machineSymbol = machineSymbol
        self.enabled = enabled
    }
}

public struct SettingsMachineRemovePrompt: Equatable, Sendable {
    public var machineID: String
    public var title: String
    public var message: String
    public var cancelTitle: String
    public var confirmTitle: String

    public init(machineID: String, title: String, message: String, cancelTitle: String, confirmTitle: String) {
        self.machineID = machineID
        self.title = title
        self.message = message
        self.cancelTitle = cancelTitle
        self.confirmTitle = confirmTitle
    }
}

public enum SettingsMachineRemoval {
    /// Non-relay confirm (use-remote-environment-registry.ts:235-239), including dependent fleet peers when known.
    public static func prompt(for machine: SettingsMachineRecord, dependentLabels: [String] = []) -> SettingsMachineRemovePrompt {
        let base = GoatL10n.sourceText("Forget \(machine.label) and its cached threads on this device. Switch it off instead to keep it saved.")
        let message: String = {
            guard let notice = HubDependents.notice(dependentLabels: dependentLabels, hubLabel: machine.label) else { return base }
            return "\(base)\n\n\(notice)"
        }()
        return SettingsMachineRemovePrompt(
            machineID: machine.id,
            title: GoatL10n.sourceText("Remove from this device?"),
            message: message,
            cancelTitle: GoatL10n.sourceText("Cancel"),
            confirmTitle: GoatL10n.sourceText("Remove")
        )
    }
}

public enum SettingsMachineCopy {
    public static var emptyTitle: String { GoatL10n.sourceText("No machine paired") }
    public static var emptyDetail: String { GoatL10n.sourceText("Pair this phone with a computer running GOAT to reach its bots, threads, and approvals here.") }
    public static var pair: String { GoatL10n.sourceText("Pair a computer") }
    public static var change: String { GoatL10n.sourceText("Change machine") }
    public static var hubBadge: String { GoatL10n.sourceText("Hub") }
    public static var hubCopy: String { GoatL10n.sourceText("Always-on primary machine that coordinates your fleet, mobile sync, and bots.") }
    public static var noHub: String { GoatL10n.sourceText("No Hub selected") }
    public static var advanced: String { GoatL10n.sourceText("Advanced") }
    public static var pairAnother: String { GoatL10n.sourceText("Pair another computer") }
    public static var tryAgain: String { GoatL10n.sourceText("Try again") }
    public static var missing: String { GoatL10n.sourceText("This environment is no longer saved on this device.") }
    public static var connectBeforeHub: String { GoatL10n.sourceText("Connect this machine before setting it as Hub.") }
    public static var manageWhenDisconnected: String { GoatL10n.sourceText("Connect this environment to manage it.") }
    public static var currentHub: String { GoatL10n.sourceText("Current Hub") }
    public static var secondary: String { GoatL10n.sourceText("Secondary machine") }
    public static var sleepNote: String { GoatL10n.sourceText("Laptops sleep when closed. Hub works best on an always-on machine like a Mac Studio, Mac mini, or Linux server.") }
    public static var routingTitle: String { GoatL10n.sourceText("Pull request routing") }
    public static var routingFooter: String { GoatL10n.sourceText("Choose environments you trust to share PR data and use each other's source control access. Enable both environments. This applies only to this client.") }
    public static var routingSaveTitle: String { GoatL10n.sourceText("Could not save pull request routing permission") }
    public static var routingSaveMessage: String { GoatL10n.sourceText("Try again before leaving this screen.") }
    public static var executionFailed: String { GoatL10n.string(.settingsHostSettingNotSaved) }
    /// Names the choice below it: which computer runs new work.
    public static var defaultComputer: String { GoatL10n.sourceText("Default computer") }
    public static var lastUsed: String { GoatL10n.sourceText("Last used") }
    public static var resetLastUsed: String { GoatL10n.sourceText("Reset to Last used") }
    public static let lastUsedID = "last"
}

enum SettingsSleepProne {
    /// isSleepProneMachine with no machine kind (packages/goat2-client/src/hubPolicy.ts:9-41).
    private static let pattern: NSRegularExpression? = try? NSRegularExpression(
        pattern: #"\b(macbook|laptop|notebook|thinkpad|xps|ultrabook|surface\s*laptop|chromebook|zenbook|gram)\b"#,
        options: [.caseInsensitive]
    )

    static func matches(_ label: String) -> Bool {
        guard let pattern else { return false }
        let range = NSRange(label.startIndex..., in: label)
        return pattern.firstMatch(in: label, range: range) != nil
    }
}

public struct SettingsHubRolePresentation: Equatable, Sendable {
    public var heading: String
    public var showsBadge: Bool
    public var copy: String
    public var sleepNote: String?
    public var disabledReason: String?
    /// There is no native hub store. The first machine stays the hub, so Set as Hub is not offered.
    public var showsSetAsHubButton: Bool
    public var canSetAsHub: Bool

    public init(heading: String, showsBadge: Bool, copy: String, sleepNote: String?, disabledReason: String?, showsSetAsHubButton: Bool, canSetAsHub: Bool) {
        self.heading = heading
        self.showsBadge = showsBadge
        self.copy = copy
        self.sleepNote = sleepNote
        self.disabledReason = disabledReason
        self.showsSetAsHubButton = showsSetAsHubButton
        self.canSetAsHub = canSetAsHub
    }
}

public enum SettingsHubRoleDerivation {
    /// evaluateMobileHubCandidate (packages/goat2-client/src/hubPolicy.ts:336-367) using only MachineSummary.
    /// Enabled is assumed (no enabled flag). Outdated is assumed false (no server-update flag). Hub is the first machine.
    public static func presentation(machine: SettingsMachineRecord, machines: [SettingsMachineRecord]) -> SettingsHubRolePresentation {
        let isCurrent = machines.first?.id == machine.id
        let canSet = !isCurrent && machine.isOnline
        let reason: String? = isCurrent || canSet ? nil : SettingsMachineCopy.connectBeforeHub
        let sleep = !isCurrent && canSet && SettingsSleepProne.matches(machine.label) ? SettingsMachineCopy.sleepNote : nil
        return SettingsHubRolePresentation(
            heading: isCurrent ? SettingsMachineCopy.currentHub : SettingsMachineCopy.secondary,
            showsBadge: isCurrent,
            copy: SettingsMachineCopy.hubCopy,
            sleepNote: sleep,
            disabledReason: reason,
            showsSetAsHubButton: false,
            canSetAsHub: canSet
        )
    }
}

public struct SettingsNotice: Equatable, Sendable {
    public var title: String
    public var message: String
    public init(title: String, message: String) {
        self.title = title
        self.message = message
    }
}

public enum SettingsPullRequestRoutingPermission: String, Equatable, Sendable, CaseIterable {
    case off
    case read
    case readWrite = "read-write"

    /// PullRequestRoutingSettings.tsx:48-64.
    public var label: String {
        switch self {
        case .off: GoatL10n.string(forKey: "notifications_turn_mode_off", defaultValue: "Off")
        case .read: GoatL10n.sourceText("Read PRs")
        case .readWrite: GoatL10n.sourceText("Read and act")
        }
    }

    public var detail: String {
        switch self {
        case .off: GoatL10n.sourceText("Keep source control requests on this environment.")
        case .read: GoatL10n.sourceText("Share PR data with other enabled environments.")
        case .readWrite: GoatL10n.sourceText("Actions may use broader source control permissions than the original environment.")
        }
    }
}

public struct SettingsPullRequestRoutingMachine: Equatable, Sendable, Identifiable {
    public var id: String
    public var label: String
    public var subtitle: String
    public var permission: SettingsPullRequestRoutingPermission
    public var canSave: Bool

    public init(id: String, label: String, subtitle: String, permission: SettingsPullRequestRoutingPermission, canSave: Bool) {
        self.id = id
        self.label = label
        self.subtitle = subtitle
        self.permission = permission
        self.canSave = canSave
    }
}

public struct SettingsPullRequestRoutingOption: Equatable, Identifiable, Sendable {
    public var id: SettingsPullRequestRoutingPermission
    public var label: String
    public var detail: String
    public var selected: Bool
    public var enabled: Bool

    public init(id: SettingsPullRequestRoutingPermission, label: String, detail: String, selected: Bool, enabled: Bool) {
        self.id = id
        self.label = label
        self.detail = detail
        self.selected = selected
        self.enabled = enabled
    }
}

public struct SettingsPullRequestRoutingRow: Identifiable, Equatable, Sendable {
    public var id: String
    public var label: String
    public var subtitle: String
    public var valueLabel: String
    public var expanded: Bool
    public var accessibilityLabel: String
    public var options: [SettingsPullRequestRoutingOption]

    public init(id: String, label: String, subtitle: String, valueLabel: String, expanded: Bool, accessibilityLabel: String, options: [SettingsPullRequestRoutingOption]) {
        self.id = id
        self.label = label
        self.subtitle = subtitle
        self.valueLabel = valueLabel
        self.expanded = expanded
        self.accessibilityLabel = accessibilityLabel
        self.options = options
    }
}

public struct SettingsPullRequestRoutingPresentation: Equatable, Sendable {
    public var title: String
    public var rows: [SettingsPullRequestRoutingRow]
    public var footer: String

    public init(title: String, rows: [SettingsPullRequestRoutingRow], footer: String) {
        self.title = title
        self.rows = rows
        self.footer = footer
    }
}

public struct SettingsHostExecutionChoice: Equatable, Sendable, Identifiable {
    public var id: String
    public var label: String
    public init(id: String, label: String) {
        self.id = id
        self.label = label
    }
}

public struct SettingsHostExecutionSnapshot: Equatable, Sendable {
    public var localName: String
    public var canWrite: Bool
    public var supportsChoice: Bool
    public var selectedID: String?
    public var choices: [SettingsHostExecutionChoice]

    public init(localName: String, canWrite: Bool, supportsChoice: Bool, selectedID: String?, choices: [SettingsHostExecutionChoice]) {
        self.localName = localName
        self.canWrite = canWrite
        self.supportsChoice = supportsChoice
        self.selectedID = selectedID
        self.choices = choices
    }
}

public struct SettingsHostExecutionPresentation: Equatable, Sendable {
    public var title: String
    public var updateMessage: String?
    public var selectedID: String?
    public var choices: [SettingsHostExecutionChoice]
    public var showsReset: Bool
    public var resetTitle: String
    public var failureMessage: String?
    public var disabled: Bool

    public init(title: String, updateMessage: String?, selectedID: String?, choices: [SettingsHostExecutionChoice], showsReset: Bool, resetTitle: String, failureMessage: String?, disabled: Bool) {
        self.title = title
        self.updateMessage = updateMessage
        self.selectedID = selectedID
        self.choices = choices
        self.showsReset = showsReset
        self.resetTitle = resetTitle
        self.failureMessage = failureMessage
        self.disabled = disabled
    }
}

@MainActor
public protocol SettingsMachinesClienting: AnyObject {
    func loadMachines() async throws -> [SettingsMachineRecord]
    func loadMachines(includeRemoteProbes: Bool) async throws -> [SettingsMachineRecord]
    func removeMachine(id: String) async throws
    func reconnectMachine(id: String) async throws -> SettingsMachineRecord
}

public extension SettingsMachinesClienting {
    func loadMachines(includeRemoteProbes: Bool) async throws -> [SettingsMachineRecord] {
        try await loadMachines()
    }
}

@MainActor
public protocol SettingsPullRequestRoutingServing: AnyObject {
    func load() async throws -> [SettingsPullRequestRoutingMachine]
    func save(environmentID: String, permission: SettingsPullRequestRoutingPermission) async throws
}

@MainActor
public protocol SettingsHostExecutionMachineServing: AnyObject {
    /// Nil hides the section, as HostExecutionMachineSetting returns null without primary settings (HostExecutionMachineSetting.tsx:14).
    func load() async throws -> SettingsHostExecutionSnapshot?
    func save(machineID: String) async throws -> Bool
}

/// Persists phone-local Paired Hosts overrides (enable/disable, user-added direct LAN/Tailnet
/// addresses, and selected Hub environment) across navigations and app launches (`P1-27`, `seq 755 P0-2`).
@MainActor
public final class SettingsMachineDeviceOverridesStore {
    public static let shared = SettingsMachineDeviceOverridesStore(source: .shared)

    private struct StoredAddress: Codable, Equatable {
        let id: String
        let address: String
        let subtitle: String
    }

    public nonisolated let source: MachineDeviceOverridesSource
    private let defaults: UserDefaults
    private let keyPrefix: String

    public init(
        defaults: UserDefaults = .standard,
        keyPrefix: String = MachineDeviceOverridesSource.defaultKeyPrefix,
        notificationCenter: NotificationCenter = .default
    ) {
        self.defaults = defaults
        self.keyPrefix = keyPrefix
        self.source = MachineDeviceOverridesSource(
            defaults: defaults,
            keyPrefix: keyPrefix,
            notificationCenter: notificationCenter
        )
    }

    private init(source: MachineDeviceOverridesSource) {
        self.defaults = .standard
        self.keyPrefix = source.keyPrefix
        self.source = source
    }

    private var disabledKey: String { keyPrefix + "disabled" }
    private var addressesKey: String { keyPrefix + "directAddresses" }
    private var hubKey: String { keyPrefix + "selectedHubId" }

    public nonisolated func snapshot() -> MachineDeviceOverridesSnapshot {
        source.snapshot()
    }

    public func isEnabled(environmentID: String) -> Bool {
        let disabled = Set(defaults.stringArray(forKey: disabledKey) ?? [])
        return !disabled.contains(environmentID)
    }

    public func setEnabled(_ enabled: Bool, for environmentID: String) {
        var disabled = Set(defaults.stringArray(forKey: disabledKey) ?? [])
        if enabled { disabled.remove(environmentID) } else { disabled.insert(environmentID) }
        defaults.set(disabled.sorted(), forKey: disabledKey)
        postDidChange(kind: .enabled, environmentID: environmentID)
    }

    public func directAddresses(for environmentID: String) -> [SettingsDirectAddressEntry] {
        guard let data = defaults.data(forKey: addressesKey),
              let map = try? JSONDecoder().decode([String: [StoredAddress]].self, from: data),
              let rows = map[environmentID] else { return [] }
        return rows.map {
            SettingsDirectAddressEntry(id: $0.id, address: $0.address, subtitle: $0.subtitle, isUserAdded: true)
        }
    }

    public func saveDirectAddresses(_ entries: [SettingsDirectAddressEntry], for environmentID: String) {
        var map: [String: [StoredAddress]] = [:]
        if let data = defaults.data(forKey: addressesKey),
           let decoded = try? JSONDecoder().decode([String: [StoredAddress]].self, from: data) {
            map = decoded
        }
        let userOnly = entries.filter(\.isUserAdded).map {
            StoredAddress(id: $0.id, address: $0.address, subtitle: $0.subtitle)
        }
        if userOnly.isEmpty { map.removeValue(forKey: environmentID) } else { map[environmentID] = userOnly }
        if let encoded = try? JSONEncoder().encode(map) { defaults.set(encoded, forKey: addressesKey) }
        postDidChange(kind: .directAddresses, environmentID: environmentID)
    }

    public var selectedHubID: String? {
        let raw = defaults.string(forKey: hubKey)?.trimmingCharacters(in: .whitespacesAndNewlines)
        return (raw?.isEmpty == false) ? raw : nil
    }

    public func setSelectedHubID(_ environmentID: String?) {
        let trimmed = environmentID?.trimmingCharacters(in: .whitespacesAndNewlines)
        if let trimmed, !trimmed.isEmpty { defaults.set(trimmed, forKey: hubKey) } else { defaults.removeObject(forKey: hubKey) }
        postDidChange(kind: .selectedHub, environmentID: trimmed)
    }

    public func forget(environmentID: String) {
        var disabled = Set(defaults.stringArray(forKey: disabledKey) ?? [])
        disabled.remove(environmentID)
        defaults.set(disabled.sorted(), forKey: disabledKey)
        if let data = defaults.data(forKey: addressesKey),
           var map = try? JSONDecoder().decode([String: [StoredAddress]].self, from: data),
           map.removeValue(forKey: environmentID) != nil,
           let encoded = try? JSONEncoder().encode(map) {
            defaults.set(encoded, forKey: addressesKey)
        }
        if selectedHubID == environmentID { defaults.removeObject(forKey: hubKey) }
        postDidChange(kind: .forget, environmentID: environmentID)
    }

    private func postDidChange(kind: MachineDeviceOverridesChangeKind, environmentID: String?) {
        var userInfo: [String: Any] = ["keyPrefix": source.keyPrefix, "changeKind": kind.rawValue]
        if let environmentID, !environmentID.isEmpty { userInfo["environmentID"] = environmentID }
        source.notificationCenter.post(name: .goatMachineDeviceOverridesDidChange, object: source, userInfo: userInfo)
    }
}

/// Workspace snapshot machines. removeMachine and reconnectMachine are the client calls this page can make.
@MainActor
public final class GoatCoreMachinesClient: SettingsMachinesClienting {
    private let client: any GoatCoreClientProtocol
    private let overridesStore: SettingsMachineDeviceOverridesStore

    public init(
        client: any GoatCoreClientProtocol,
        overridesStore: SettingsMachineDeviceOverridesStore = .shared
    ) {
        self.client = client
        self.overridesStore = overridesStore
    }

    public func loadMachines() async throws -> [SettingsMachineRecord] {
        try await loadMachines(includeRemoteProbes: true)
    }

    public func loadMachines(includeRemoteProbes: Bool) async throws -> [SettingsMachineRecord] {
        var records = try await client.loadWorkspaceSnapshot().machines.map { summary -> SettingsMachineRecord in
            var record = SettingsMachineRecord(summary: summary)
            record.enabled = overridesStore.isEnabled(environmentID: summary.id)
            return record
        }
        if let live = try? await mobileLiveClient(client) {
            records = await live.enrichSettingsMachineRecords(records, fetchComputerUse: includeRemoteProbes)
        }
        return records
    }

    public func removeMachine(id: String) async throws {
        _ = try await client.removeMachine(id: id)
        overridesStore.forget(environmentID: id)
    }

    public func reconnectMachine(id: String) async throws -> SettingsMachineRecord {
        var record = SettingsMachineRecord(summary: try await client.reconnectMachine(id: id))
        record.enabled = overridesStore.isEnabled(environmentID: id)
        if let live = try? await mobileLiveClient(client) {
            record = (await live.enrichSettingsMachineRecords([record])).first ?? record
        }
        return record
    }
}
