import Foundation

/// A machine visible in the New Terminal launcher (RN `NewTerminalSheet.tsx:127-146`, `useFleetMachines`).
public struct TerminalLauncherMachineInfo: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let nodeId: String
    public let label: String
    public let transportEnvironmentId: String
    /// True when the machine is online or degraded (`fleetMachineIsOnline`).
    public let isAwake: Bool
    /// True when the transport carries `AuthTerminalOperateScope` (`readEnvironmentScope`).
    public let canOperateTerminal: Bool

    public var isDirect: Bool {
        transportEnvironmentId == id
    }

    public init(
        id: String,
        nodeId: String? = nil,
        label: String,
        transportEnvironmentId: String? = nil,
        isAwake: Bool,
        canOperateTerminal: Bool = true
    ) {
        self.id = id
        let resolvedTransport = transportEnvironmentId ?? TerminalLauncherLogic.machineTransportId(id)
        self.transportEnvironmentId = resolvedTransport
        if let nodeId {
            self.nodeId = nodeId
        } else {
            self.nodeId = TerminalLauncherLogic.parseRemoteMachineKey(id)?.nodeId ?? id
        }
        self.label = label
        self.isAwake = isAwake
        self.canOperateTerminal = canOperateTerminal
    }
}

/// A thread shell candidate for joining a terminal on a machine (RN `NewTerminalSheet.tsx:110-125`).
public struct TerminalLauncherThreadInfo: Identifiable, Sendable, Equatable, Hashable {
    public var id: String { "\(environmentId):\(threadId)" }
    public let threadId: String
    public let environmentId: String
    public let remoteMachineNodeId: String?
    public let projectId: String?
    public let worktreePath: String?
    public let projectWorkspaceRoot: String?
    public let updatedAtMs: Int64
    public let isSideChat: Bool

    public init(
        threadId: String,
        environmentId: String,
        remoteMachineNodeId: String? = nil,
        projectId: String? = nil,
        worktreePath: String? = nil,
        projectWorkspaceRoot: String? = nil,
        updatedAtMs: Int64,
        isSideChat: Bool = false
    ) {
        self.threadId = threadId
        self.environmentId = environmentId
        self.remoteMachineNodeId = remoteMachineNodeId
        self.projectId = projectId
        self.worktreePath = worktreePath
        self.projectWorkspaceRoot = projectWorkspaceRoot
        self.updatedAtMs = updatedAtMs
        self.isSideChat = isSideChat
    }
}

/// Host execution-machine settings & fleet metadata (RN `useExecutionMachine` / `mobileExecutionMachines`).
public struct TerminalLauncherExecutionConfig: Sendable, Equatable, Hashable {
    public let primaryEnvironmentId: String?
    public let localNodeId: String?
    public let localName: String
    public let hubNodeId: String?
    public let fleetKnown: Bool
    /// Host setting `defaultExecutionMachine` (`"last"`, `"hub"`, a machine nodeId, or `nil`).
    public let defaultExecutionMachineSetting: String?
    public let settingsKnown: Bool
    public let settingsReadFailed: Bool

    public init(
        primaryEnvironmentId: String?,
        localNodeId: String? = nil,
        localName: String = "",
        hubNodeId: String? = nil,
        fleetKnown: Bool = true,
        defaultExecutionMachineSetting: String? = "last",
        settingsKnown: Bool = true,
        settingsReadFailed: Bool = false
    ) {
        self.primaryEnvironmentId = primaryEnvironmentId
        self.localNodeId = localNodeId ?? primaryEnvironmentId
        self.localName = localName
        self.hubNodeId = hubNodeId
        self.fleetKnown = fleetKnown
        self.defaultExecutionMachineSetting = defaultExecutionMachineSetting
        self.settingsKnown = settingsKnown
        self.settingsReadFailed = settingsReadFailed
    }
}

/// Model selection sent to `threadEnvironment.create` (RN `NewTerminalSheet.tsx:211-224`).
public struct TerminalLauncherModelSelection: Sendable, Equatable, Hashable {
    public let instanceId: String
    public let model: String

    public init(instanceId: String, model: String) {
        self.instanceId = instanceId
        self.model = model
    }
}

/// A selectable model option on a direct host (RN `buildModelOptions` -> `resolveNewTaskModelSelection`).
public struct TerminalLauncherModelOption: Sendable, Equatable, Hashable {
    public let selection: TerminalLauncherModelSelection
    public let isDefault: Bool
    public let isUnavailable: Bool

    public init(
        selection: TerminalLauncherModelSelection,
        isDefault: Bool = false,
        isUnavailable: Bool = false
    ) {
        self.selection = selection
        self.isDefault = isDefault
        self.isUnavailable = isUnavailable
    }
}

/// Snapshot of host data read by `NewTerminalSheet`.
public struct TerminalLauncherSnapshot: Sendable, Equatable {
    public let machines: [TerminalLauncherMachineInfo]
    public let threads: [TerminalLauncherThreadInfo]
    public let executionConfig: TerminalLauncherExecutionConfig
    public let modelOptionsByEnvironmentId: [String: [TerminalLauncherModelOption]]
    /// Existing terminal IDs keyed by `threadKey(environmentId:threadId:)` (RN `useTerminalSummariesAcross`).
    public let listedTerminalIdsByThreadKey: [String: [String]]

    public static func threadKey(environmentId: String, threadId: String) -> String {
        "\(environmentId):\(threadId)"
    }

    public init(
        machines: [TerminalLauncherMachineInfo],
        threads: [TerminalLauncherThreadInfo],
        executionConfig: TerminalLauncherExecutionConfig,
        modelOptionsByEnvironmentId: [String: [TerminalLauncherModelOption]] = [:],
        listedTerminalIdsByThreadKey: [String: [String]] = [:]
    ) {
        self.machines = machines
        self.threads = threads
        self.executionConfig = executionConfig
        self.modelOptionsByEnvironmentId = modelOptionsByEnvironmentId
        self.listedTerminalIdsByThreadKey = listedTerminalIdsByThreadKey
    }
}

/// Payload for `threadEnvironment.create` when opening a terminal on a paired machine with no chat yet
/// (`NewTerminalSheet.tsx:218-231`).
public struct CreateTerminalBackingThreadRequest: Sendable, Equatable, Hashable {
    public let environmentId: String
    public let threadId: String
    public let projectId: String
    public let title: String
    public let modelSelection: TerminalLauncherModelSelection
    public let runtimeMode: String
    public let interactionMode: String
    public let branch: String?
    public let worktreePath: String?
    public let creationSource: String

    public init(
        environmentId: String,
        threadId: String,
        projectId: String,
        title: String = "New chat",
        modelSelection: TerminalLauncherModelSelection,
        runtimeMode: String = "full-access",
        interactionMode: String = "default",
        branch: String? = nil,
        worktreePath: String? = nil,
        creationSource: String = "mobile"
    ) {
        self.environmentId = environmentId
        self.threadId = threadId
        self.projectId = projectId
        self.title = title
        self.modelSelection = modelSelection
        self.runtimeMode = runtimeMode
        self.interactionMode = interactionMode
        self.branch = branch
        self.worktreePath = worktreePath
        self.creationSource = creationSource
    }
}
