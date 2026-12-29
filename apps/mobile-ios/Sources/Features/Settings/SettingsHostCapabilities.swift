import Foundation

/// A paired machine as the Settings list sees it.
public struct SettingsHubMachine: Identifiable, Equatable, Sendable {
    public let id: String
    public let label: String
    /// Shown as the scope menu subtitle when non-empty (RN `displayUrl`).
    public let hostAddress: String
    /// RN `connectionState === "connected"`.
    public let isOnline: Bool
    /// RN `connectionState === "error"` with a connection error.
    public let hasConnectionError: Bool
    /// Optional human-readable error string for the checklist diagnostics banner.
    public let connectionError: String?
    /// True for machines directly paired with this device; false for fleet peers reached via a hub.
    public let isDirectPaired: Bool

    public init(
        id: String,
        label: String,
        hostAddress: String,
        isOnline: Bool,
        hasConnectionError: Bool,
        connectionError: String? = nil,
        isDirectPaired: Bool = true
    ) {
        self.id = id
        self.label = label
        self.hostAddress = hostAddress
        self.isOnline = isOnline
        self.hasConnectionError = hasConnectionError
        self.connectionError = connectionError
        self.isDirectPaired = isDirectPaired
    }

    /// Maps the client's machine summary: online or degraded is connected; an expired sign-in is a connection error.
    public init(summary: MachineSummary) {
        self.init(
            id: summary.id,
            label: summary.name,
            hostAddress: summary.hostAddress,
            isOnline: summary.status == .online || summary.status == .degraded,
            hasConnectionError: summary.status == .authExpired,
            connectionError: summary.status == .authExpired ? GoatL10n.sourceText("Sign-in expired. Reconnect this computer.") : nil,
            isDirectPaired: summary.isDirectPaired
        )
    }
}

/// A project group the scope menu can select (RN `projectGroups`).
public struct SettingsProjectGroup: Identifiable, Equatable, Sendable {
    public let key: String
    public let label: String
    public let archived: Bool
    public var id: String { key }

    public init(key: String, label: String, archived: Bool) {
        self.key = key
        self.label = label
        self.archived = archived
    }
}

/// The live computer's Computer Use status (RN `computerUseChecklistSignal` input).
public struct SettingsComputerUseStatus: Equatable, Sendable {
    /// False for RN `platform === "other"`.
    public let platformSupported: Bool
    /// Agents can use it there (tools available, or a running driver on older hosts).
    public let ready: Bool

    public init(platformSupported: Bool, ready: Bool) {
        self.platformSupported = platformSupported
        self.ready = ready
    }
}

/// Host facts that decide whether a Settings row shows. Every field is optional: nil means the native client
/// does not expose the call yet, and the row stays hidden, as RN hides it for a host that cannot serve it.
public struct SettingsHostCapabilities: Equatable, Sendable {
    /// Account status call (Account row). RN shows Account for GOAT 2 hosts; hidden here until the call exists.
    public var account: Bool?
    /// RN `useMobileGoatBotHomeSettings().supported` (GOAT Bot, Channels, Connectors rows).
    public var goatBotHomeSupported: Bool?
    /// Machines whose Memory is reachable (RN `useMemoryReachable`).
    public var memoryReachableMachineIDs: Set<String>?
    /// Project groups for the scope menu and Overview row.
    public var projectGroups: [SettingsProjectGroup]?
    /// The live computer's Computer Use status (checklist step).
    public var computerUseStatus: SettingsComputerUseStatus?
    /// Machines the hub reaches in total (RN `useFleetMachineCounts().fleetTotal`).
    public var fleetMachineCount: Int?

    public init(
        account: Bool? = nil,
        goatBotHomeSupported: Bool? = nil,
        memoryReachableMachineIDs: Set<String>? = nil,
        projectGroups: [SettingsProjectGroup]? = nil,
        computerUseStatus: SettingsComputerUseStatus? = nil,
        fleetMachineCount: Int? = nil
    ) {
        self.account = account
        self.goatBotHomeSupported = goatBotHomeSupported
        self.memoryReachableMachineIDs = memoryReachableMachineIDs
        self.projectGroups = projectGroups
        self.computerUseStatus = computerUseStatus
        self.fleetMachineCount = fleetMachineCount
    }

    /// What production passes today: the client exposes none of these calls.
    public static let notExposed = SettingsHostCapabilities()
}
