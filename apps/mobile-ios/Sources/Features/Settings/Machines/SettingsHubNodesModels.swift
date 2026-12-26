import Foundation

/// Hub access notice variants (RN HubAccessNotice.tsx + hubNodes.ts:212-238).
public enum SettingsHubAccessNoticeKind: Equatable, Sendable {
    case updateHub
    case hubOff
    case noAccess

    public var title: String { title(locale: nil) }

    func title(locale: Locale?) -> String {
        switch self {
        case .updateHub: GoatL10n.sourceText("Update GOAT on the hub", locale: locale)
        case .hubOff: GoatL10n.sourceText("Hub access is off", locale: locale)
        case .noAccess: GoatL10n.sourceText("This phone needs hub access", locale: locale)
        }
    }

    public func body(hubLabel: String) -> String { body(hubLabel: hubLabel, locale: nil) }

    func body(hubLabel: String, locale: Locale?) -> String {
        switch self {
        case .updateHub:
            GoatL10n.sourceText("\(hubLabel) runs a GOAT that cannot open its devices for this phone. Update GOAT there, then pair again with hub access.", locale: locale)
        case .hubOff:
            GoatL10n.sourceText("Turn on Hub on \(hubLabel) in Settings on desktop or web to reach its devices from this phone.", locale: locale)
        case .noAccess:
            GoatL10n.sourceText("Scan a new pairing QR code from \(hubLabel) with hub access enabled to manage its devices here.", locale: locale)
        }
    }

    public var showsScanNewQR: Bool { self == .noAccess }
}

public struct SettingsHubTarget: Identifiable, Equatable, Sendable {
    public var id: String
    public var label: String
    public var connected: Bool

    public init(id: String, label: String, connected: Bool) {
        self.id = id
        self.label = label
        self.connected = connected
    }
}

public struct SettingsHubDisposableMachine: Identifiable, Equatable, Sendable {
    public var id: String
    public var name: String
    public var message: String
    public var ownerLabel: String
    public var stillInPen: Bool

    public init(id: String, name: String, message: String, ownerLabel: String, stillInPen: Bool = false) {
        self.id = id
        self.name = name
        self.message = message
        self.ownerLabel = ownerLabel
        self.stillInPen = stillInPen
    }
}

public enum SettingsHubDisposableState: Equatable, Sendable {
    case unsupported
    case available(enabled: Bool, capSummary: String?, consentText: String?, machines: [SettingsHubDisposableMachine], error: String?)
}

public struct SettingsHubChildSetupStep: Identifiable, Equatable, Sendable {
    public enum Status: String, Equatable, Sendable {
        case waiting = "Waiting"
        case inProgress = "In progress"
        case done = "Done"
        case failed = "Failed"
    }

    public var id: String
    public var label: String
    public var status: Status

    public init(id: String, label: String, status: Status) {
        self.id = id
        self.label = label
        self.status = status
    }
}

public struct SettingsHubChildSetupState: Equatable, Sendable {
    public enum Tone: Equatable, Sendable { case neutral, success, warning, danger }

    public var statusLabel: String
    public var tone: Tone
    public var detail: String?
    public var verifiedText: String?
    public var steps: [SettingsHubChildSetupStep]
    public var actionTitle: String?
    public var note: String?
    public var error: String?

    public init(
        statusLabel: String,
        tone: Tone = .neutral,
        detail: String? = nil,
        verifiedText: String? = nil,
        steps: [SettingsHubChildSetupStep] = [],
        actionTitle: String? = nil,
        note: String? = nil,
        error: String? = nil
    ) {
        self.statusLabel = statusLabel
        self.tone = tone
        self.detail = detail
        self.verifiedText = verifiedText
        self.steps = steps
        self.actionTitle = actionTitle
        self.note = note
        self.error = error
    }
}

public struct SettingsHubImportNotice: Identifiable, Equatable, Sendable {
    public var id: String
    public var text: String

    public init(id: String, text: String) {
        self.id = id
        self.text = text
    }
}

public struct SettingsHubNodeRow: Identifiable, Equatable, Sendable {
    public var id: String
    public var label: String
    public var transportSummary: String?
    public var routesSummary: String?
    public var status: String
    public var isOnline: Bool
    public var lastSeenText: String?
    public var classBadges: [String]
    public var facts: [String]
    public var missingCLIs: [String]
    public var childOptIn: Bool?
    public var removable: Bool
    public var nonRemovableNote: String?
    public var childSetup: SettingsHubChildSetupState?

    public init(
        id: String,
        label: String,
        transportSummary: String? = nil,
        routesSummary: String? = nil,
        status: String = "Unknown",
        isOnline: Bool = false,
        lastSeenText: String? = nil,
        classBadges: [String] = [],
        facts: [String] = [],
        missingCLIs: [String] = [],
        childOptIn: Bool? = nil,
        removable: Bool = true,
        nonRemovableNote: String? = nil,
        childSetup: SettingsHubChildSetupState? = nil
    ) {
        self.id = id
        self.label = label
        self.transportSummary = transportSummary
        self.routesSummary = routesSummary
        self.status = status
        self.isOnline = isOnline
        self.lastSeenText = lastSeenText
        self.classBadges = classBadges
        self.facts = facts
        self.missingCLIs = missingCLIs
        self.childOptIn = childOptIn
        self.removable = removable
        self.nonRemovableNote = nonRemovableNote
        self.childSetup = childSetup
    }
}

public struct SettingsHubNodesSnapshot: Equatable, Sendable {
    public var hubID: String
    public var hubLabel: String
    public var hubConnected: Bool
    public var accessNotice: SettingsHubAccessNoticeKind?
    public var autoJoinCloudMachines: Bool
    public var disposable: SettingsHubDisposableState
    public var connectProxyEnabled: Bool?
    public var supportsDeviceList: Bool
    public var errorText: String?
    public var relayWarning: String?
    public var openCodexLinkError: String?
    public var importNotices: [SettingsHubImportNotice]
    public var nodes: [SettingsHubNodeRow]

    public init(
        hubID: String,
        hubLabel: String,
        hubConnected: Bool,
        accessNotice: SettingsHubAccessNoticeKind? = nil,
        autoJoinCloudMachines: Bool = false,
        disposable: SettingsHubDisposableState = .unsupported,
        connectProxyEnabled: Bool? = nil,
        supportsDeviceList: Bool = true,
        errorText: String? = nil,
        relayWarning: String? = nil,
        openCodexLinkError: String? = nil,
        importNotices: [SettingsHubImportNotice] = [],
        nodes: [SettingsHubNodeRow] = []
    ) {
        self.hubID = hubID
        self.hubLabel = hubLabel
        self.hubConnected = hubConnected
        self.accessNotice = accessNotice
        self.autoJoinCloudMachines = autoJoinCloudMachines
        self.disposable = disposable
        self.connectProxyEnabled = connectProxyEnabled
        self.supportsDeviceList = supportsDeviceList
        self.errorText = errorText
        self.relayWarning = relayWarning
        self.openCodexLinkError = openCodexLinkError
        self.importNotices = importNotices
        self.nodes = nodes
    }
}

@MainActor
public protocol SettingsHubNodesServing: AnyObject {
    func loadTargets() async -> [SettingsHubTarget]
    func loadSnapshot(hubID: String, hubLabel: String, hubConnected: Bool) async throws -> SettingsHubNodesSnapshot
    func setAutoJoinCloudMachines(hubID: String, enabled: Bool) async throws
    func setAttachDisposableMachines(hubID: String, enabled: Bool) async throws
    func refreshDisposableMachines(hubID: String) async throws
    func setConnectProxy(hubID: String, enabled: Bool) async throws
    func checkAll(hubID: String) async throws
    func checkNode(hubID: String, nodeID: String) async throws
    func removeNode(hubID: String, nodeID: String) async throws
    func dismissNotice(hubID: String, noticeID: String) async throws
    func setChildOptIn(hubID: String, nodeID: String, enabled: Bool) async throws
    func triggerChildSetup(hubID: String, nodeID: String) async throws
}

/// Default client adapter for Hub devices when the host has not yet exposed native hub-node RPCs.
/// Matches RN SettingsHubNodes--default.png fallback state cleanly.
@MainActor
public final class DefaultSettingsHubNodesService: SettingsHubNodesServing {
    private let machines: @MainActor () -> [SettingsMachineRecord]
    private var autoJoinByHub: [String: Bool] = [:]

    public init(machines: @escaping @MainActor () -> [SettingsMachineRecord]) {
        self.machines = machines
    }

    public func loadTargets() async -> [SettingsHubTarget] {
        machines().map { SettingsHubTarget(id: $0.id, label: $0.label, connected: $0.isOnline) }
    }

    public func loadSnapshot(hubID: String, hubLabel: String, hubConnected: Bool) async throws -> SettingsHubNodesSnapshot {
        SettingsHubNodesSnapshot(
            hubID: hubID,
            hubLabel: hubLabel,
            hubConnected: hubConnected,
            accessNotice: .updateHub,
            autoJoinCloudMachines: autoJoinByHub[hubID] ?? false,
            disposable: .unsupported,
            connectProxyEnabled: nil,
            supportsDeviceList: false,
            errorText: nil,
            relayWarning: nil,
            openCodexLinkError: "Could not read OpenCodex link state. SocketReadError: Method \"server.getHostStatus\" is not supported by this host",
            importNotices: [],
            nodes: []
        )
    }

    public func setAutoJoinCloudMachines(hubID: String, enabled: Bool) async throws {
        autoJoinByHub[hubID] = enabled
    }
    public func setAttachDisposableMachines(hubID: String, enabled: Bool) async throws {}
    public func refreshDisposableMachines(hubID: String) async throws {}
    public func setConnectProxy(hubID: String, enabled: Bool) async throws {}
    public func checkAll(hubID: String) async throws {}
    public func checkNode(hubID: String, nodeID: String) async throws {}
    public func removeNode(hubID: String, nodeID: String) async throws {}
    public func dismissNotice(hubID: String, noticeID: String) async throws {}
    public func setChildOptIn(hubID: String, nodeID: String, enabled: Bool) async throws {}
    public func triggerChildSetup(hubID: String, nodeID: String) async throws {}
}
