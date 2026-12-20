import Foundation

/// Explicit errors surfaced across the `GoatCoreClientProtocol` boundary.
public enum GoatCoreError: Error, Sendable, Equatable, LocalizedError {
    /// M1-INT UniFFI / M2-A GoatMobileKit concrete bridge has not been attached to this build.
    case coreBindingNotAttached(operation: String)
    /// Host environment is currently unreachable or disconnected.
    case environmentOffline(environmentID: String)
    /// Host authentication token or pairing session expired and must be re-authenticated.
    case authExpired(environmentID: String)
    /// Pairing URI, QR payload, or manual pairing code failed validation.
    case invalidPairingInput(reason: String)
    /// Backend/RPC failure returned from Rust core.
    case rpcFailure(message: String)
    /// Pen transport outbound queue is temporarily saturated (backpressure).
    case transportBackpressure
    case mcpAppRefused(reason: String)
    case remoteOutdated

    public var errorDescription: String? {
        switch self {
        case .coreBindingNotAttached(let operation):
            return "GOAT native core bridge is not attached for \(operation). Link M1-INT UniFFI + M2-A GoatMobileKit to connect."
        case .environmentOffline(let environmentID):
            return "Machine \(environmentID) is offline."
        case .authExpired(let environmentID):
            return "Session for \(environmentID) expired. Re-pair or sign in again to reconnect."
        case .invalidPairingInput(let reason):
            return reason
        case .rpcFailure(let message):
            return message
        case .transportBackpressure:
            return GoatTypography.isKoreanLocale(GoatL10n.activeLocale)
                ? "연결이 잠시 혼잡합니다. 잠시 후 다시 시도해 주세요."
                : "Connection is busy right now. Please try again in a moment."
        case .mcpAppRefused(let reason):
            // RN `McpAppRequestError.message` (`packages/contracts/src/mcpApps.ts:78-93`); an unknown reason reads as a failed request.
            switch reason {
            case "not-an-app": return "This tool call has no MCP app."
            case "provider-unsupported": return "This thread's provider cannot run MCP app requests."
            case "session-stopped":
                return "The app's thread is not running. Send a message in the thread that created it to use the app again."
            case "tool-not-callable": return "This app cannot call that tool."
            case "unsupported-content": return "Only text and structured content are supported."
            default: return "The app's MCP server request failed."
            }
        case .remoteOutdated:
            return "The remote machine needs an update."
        }
    }

    /// Formats any error (including raw UniFFI `GoatClientCore.FfiNativeClientError.*` debug strings)
    /// into a clean, user-facing message that never exposes internal Swift enum or Rust subsystem names.
    public static func userFacingMessage(
        for error: any Error,
        fallback: String = "Something went wrong. Try again."
    ) -> String {
        if let coreError = error as? GoatCoreError {
            let desc = (coreError.errorDescription ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            if case .rpcFailure = coreError {
                return sanitizeErrorText(desc, fallback: fallback)
            }
            return desc.isEmpty ? fallback : desc
        }
        let localized = error.localizedDescription.trimmingCharacters(in: .whitespacesAndNewlines)
        let described = String(describing: error).trimmingCharacters(in: .whitespacesAndNewlines)
        // Prefer `described` when `localizedDescription` is Apple's generic NSCocoaErrorDomain wrapper.
        let raw = (localized.isEmpty || localized.contains("The operation couldn’t be completed") || localized.contains("The operation couldn't be completed"))
            ? described
            : localized
        return sanitizeErrorText(raw, fallback: fallback)
    }

    /// Sanitizes an error string so raw UniFFI / Rust transport diagnostics never reach user alerts.
    public static func sanitizeErrorText(
        _ raw: String,
        fallback: String = "Something went wrong. Try again."
    ) -> String {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return fallback }
        let lower = trimmed.lowercased()
        let isKo = GoatTypography.isKoreanLocale(GoatL10n.activeLocale)

        if lower.contains("outbound queue full") || lower.contains("backpressure") {
            return isKo
                ? "연결이 잠시 혼잡합니다. 잠시 후 다시 시도해 주세요."
                : "Connection is busy right now. Please try again in a moment."
        }
        if lower.contains("not_authorized") || lower.contains("unauthorized") || lower.contains("4401") || lower.contains("auth expired") {
            return isKo
                ? "세션이 만료되었습니다. 다시 연결하거나 로그인해 주세요."
                : "Session expired. Reconnect or sign in again."
        }
        if lower.contains("timed out") || lower.contains("timeout") || lower.contains("deadline") {
            return isKo
                ? "요청 시간이 초과되었습니다. 다시 시도해 주세요."
                : "The request timed out. Please try again."
        }
        if lower.contains("socket closed") || lower.contains("node offline") || lower.contains("4404") || lower.contains("not connected") {
            return isKo
                ? "기기가 오프라인 상태입니다. 다시 연결된 후 시도해 주세요."
                : "Machine is offline. Try again once it reconnects."
        }

        let isRawBridgeError = trimmed.contains("FfiNativeClientError")
            || trimmed.contains("GoatClientCore.")
            || trimmed.contains("SubsystemFailed(")
            || trimmed.contains("FfiRpcError")
            || trimmed.contains("PenTransportError")
            || trimmed.contains("The operation couldn’t be completed")
            || trimmed.contains("The operation couldn't be completed")
        if isRawBridgeError {
            return isKo
                ? "일시적인 연결 오류가 발생했습니다. 잠시 후 다시 시도해 주세요."
                : fallback
        }
        return trimmed
    }

    /// True when an error represents transient Pen outbound queue backpressure (safe to retry with brief backoff).
    public static func isTransportBackpressure(_ error: any Error) -> Bool {
        if let coreError = error as? GoatCoreError, case .transportBackpressure = coreError {
            return true
        }
        let combined = "\(error.localizedDescription) \(String(describing: error))".lowercased()
        return combined.contains("outbound queue full")
            || combined.contains("backpressure")
            || combined.contains("connection is busy")
    }
}

public enum MachineConnectionStatus: String, Sendable, Equatable, Codable {
    case online
    case connecting
    case degraded
    case offline
    case authExpired
}

public enum ConnectionRouteKind: String, Sendable, Equatable, Codable {
    case directLAN = "Direct LAN"
    case tailscaleDirect = "Tailscale Direct"
    case penRelay = "Pen Relay"

    public var sfSymbol: String {
        switch self {
        case .directLAN:
            return "wifi"
        case .tailscaleDirect:
            return "network"
        case .penRelay:
            return "point.3.connected.trianglepath.dotted"
        }
    }

    public static func inferred(from transportLabel: String) -> ConnectionRouteKind {
        let lower = transportLabel.lowercased()
        if lower.contains("tailscale") {
            return .tailscaleDirect
        }
        if lower.contains("lan") || lower.contains("direct") {
            return .directLAN
        }
        return .penRelay
    }
}

public struct MachineSummary: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let name: String
    public let transportLabel: String
    public let routeKind: ConnectionRouteKind
    public let status: MachineConnectionStatus
    public let activeThreadCount: Int
    public let hostAddress: String
    public let latencyMillis: Int?
    /// Cached per-machine counts from Rust `shell_summary` for non-live machines (`R7-06`, RN `useFleetMachines.ts:317-366`).
    /// Nil for live machines (whose counts come from live host frames) or when unavailable.
    public let waitingCount: Int?
    public let runningCount: Int?

    public init(
        id: String,
        name: String,
        transportLabel: String,
        status: MachineConnectionStatus,
        activeThreadCount: Int,
        routeKind: ConnectionRouteKind? = nil,
        hostAddress: String = "",
        latencyMillis: Int? = nil,
        waitingCount: Int? = nil,
        runningCount: Int? = nil
    ) {
        self.id = id
        self.name = name
        self.transportLabel = transportLabel
        self.routeKind = routeKind ?? ConnectionRouteKind.inferred(from: transportLabel)
        self.status = status
        self.activeThreadCount = activeThreadCount
        self.hostAddress = hostAddress
        self.latencyMillis = latencyMillis
        self.waitingCount = waitingCount
        self.runningCount = runningCount
    }
}

public enum BotActivityState: String, Sendable, Equatable, Codable {
    case working
    case needsAttention
    case idle
    case offline
}

/// Decoded wire `BotFace` (`crates/goat2-contracts/src/bot.rs:193-213`): preset shape / emoji,
/// accent color, GOAT mark flag, and optional host-managed custom avatar image (`/api/bots/avatars/...`).
public struct BotFaceDescriptor: Sendable, Equatable, Hashable, Codable {
    public let shape: String
    public let color: String
    public let isGoat: Bool
    public let imageURL: String?
    public let imageCrop: String?

    public init(
        shape: String,
        color: String,
        isGoat: Bool,
        imageURL: String? = nil,
        imageCrop: String? = nil
    ) {
        self.shape = shape
        self.color = color
        self.isGoat = isGoat
        self.imageURL = imageURL
        self.imageCrop = imageCrop
    }

    public static func decode(from raw: [String: Any]?, isMain: Bool) -> BotFaceDescriptor? {
        guard let raw else { return nil }
        let shape = (raw["shape"] as? String)?
            .trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let color = (raw["color"] as? String)?
            .trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let isGoat = (raw["goat"] as? Bool) ?? (isMain && shape.isEmpty)
        let imageURL = (raw["imageUrl"] as? String)?
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .flatMapNonEmpty
        let imageCrop = (raw["imageCrop"] as? String)?
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .lowercased()
            .flatMapNonEmpty
        guard !shape.isEmpty || !color.isEmpty || imageURL != nil || raw["goat"] != nil else {
            return nil
        }
        return BotFaceDescriptor(
            shape: shape,
            color: color,
            isGoat: isGoat,
            imageURL: imageURL,
            imageCrop: imageCrop
        )
    }
}

private extension String {
    var flatMapNonEmpty: String? { isEmpty ? nil : self }
}

public struct BotRosterItem: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let name: String
    public let roleSummary: String
    /// The machine the bot lives on (RN roster `environmentId`); the view names it from the workspace's machines.
    public let machineID: String
    public let activityState: BotActivityState
    /// The bot's own conversation waits on the person (RN `isThreadWaitingForUser`, BotsTabScreen.rosterStatus.ts:30-38).
    public let needsYou: Bool
    public let unreadCount: Int
    public let activeThreadID: String?
    public let isOwnedAgent: Bool
    /// Asks the bot owns that wait on the person (RN `countBotOwnedAsks`, BotsTabScreen.tsx:485-492).
    public let ownedAskCount: Int
    /// When the bot's current run started (RN `resolveWorkingStartedAtMs`, BotsTabScreen.rosterStatus.ts:40-65).
    public let workingStartedAt: Date?
    /// The latest answer in the bot's conversation, as markdown (RN `source.latestAnswerExcerpt`).
    public let latestAnswerExcerpt: String?
    /// The bot's configured face preset, color, emoji, or custom avatar image (`BotProfile.face`).
    public let face: BotFaceDescriptor?

    public init(
        id: String,
        name: String,
        roleSummary: String,
        machineID: String,
        activityState: BotActivityState,
        needsYou: Bool,
        unreadCount: Int,
        activeThreadID: String?,
        isOwnedAgent: Bool = true,
        ownedAskCount: Int = 0,
        workingStartedAt: Date? = nil,
        latestAnswerExcerpt: String? = nil,
        face: BotFaceDescriptor? = nil
    ) {
        self.id = id
        self.name = name
        self.roleSummary = roleSummary
        self.machineID = machineID
        self.activityState = activityState
        self.needsYou = needsYou
        self.unreadCount = unreadCount
        self.activeThreadID = activeThreadID
        self.isOwnedAgent = isOwnedAgent
        self.ownedAskCount = ownedAskCount
        self.workingStartedAt = workingStartedAt
        self.latestAnswerExcerpt = latestAnswerExcerpt
        self.face = face
    }
}

public enum ThreadRunState: String, Sendable, Equatable, Codable {
    case running
    case needsApproval
    case idle
    case failed
}

/// The host's thread status (`FfiThreadStatus`, RN `ThreadListStatus`, `threadListPriority.ts:9-17`). The row
/// words it; `ready` is the default and shows no word.
public enum ThreadListStatus: String, Sendable, Equatable, Hashable, Codable, CaseIterable {
    case approval
    case input
    case request
    case working
    case waiting
    case failed
    case limited
    case ready

    /// The coarse run state older callers read.
    public var runState: ThreadRunState {
        switch self {
        case .approval, .input, .request: return .needsApproval
        case .working, .waiting: return .running
        case .failed, .limited: return .failed
        case .ready: return .idle
        }
    }

    /// A status for callers that only know the coarse run state.
    public init(runState: ThreadRunState) {
        switch runState {
        case .needsApproval: self = .approval
        case .running: self = .working
        case .failed: self = .failed
        case .idle: self = .ready
        }
    }
}

public struct ThreadSummary: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public private(set) var title: String
    public let projectName: String
    public let machineID: String
    public let machineName: String
    public let previewText: String
    /// When the thread last changed (`FfiThreadSummary.updated_at_ms`); the row formats it. Nil when unknown.
    public let updatedAt: Date?
    /// RN `threadLastPromptAt`: `max(createdAt, latestUserAuthoredMessageAt ?? latestUserMessageAt)` used
    /// by `sortByRankThenPrompt` so streaming `updatedAt` churn never reorders Priority rows. Nil when unknown.
    public let lastPromptAt: Date?
    /// The thread's provider driver (RN `runtime.providerInstanceId ?? modelSelection.instanceId` resolved to its driver,
    /// e.g. "codex"); nil when the client does not send it (e.g. `FfiThreadSummary` cache records do not carry it).
    public let providerID: String?
    /// The host status (`FfiThreadSummary.status`).
    public let status: ThreadListStatus
    /// The host project id (`FfiThreadSummary.project_id`).
    public let projectID: String
    /// The project record the client joins by environment and project id (`FfiProjectRecord.title` and
    /// `workspace_root`); nil when the client has none.
    public let projectTitle: String?
    public let projectWorkspaceRoot: String?
    public let unreadCount: Int
    public private(set) var isPinned: Bool
    public private(set) var isArchived: Bool
    public let isOwnedAgent: Bool
    /// True when the card is a bot's session thread (`kind == "bot"` / `botId != nil`).
    public let botSession: Bool?
    /// Host `botWorkKind` (`"coding"` / `"general"`), nil when absent.
    public let botWorkKind: String?
    /// Origin launcher kind or thread id from `launchedBy`, nil when started directly.
    public let launchedBy: String?
    /// Origin launcher mechanism from `launchedBy.via` (e.g. `"thread_launch"`, `"delegate_task"`), nil when absent.
    public let launchedByVia: String?
    /// Origin launcher environment id from `launchedBy.environmentId` for cross-machine launches, nil when local/absent.
    public let launchedByEnvironmentID: String?
    /// Parent thread id from `parent.threadId` or `launchedBy.threadId`.
    public let lineageParentThreadID: String?
    /// Lineage relationship kind (`parent.relationship` / `launchedBy.kind`), nil when absent.
    public let lineageRelationship: String?
    /// Main thread id for a side chat (`sideChatOf`), nil when not a side chat.
    public let sideChatOfThreadID: String?
    /// Direct parent thread id from `ThreadCard.parent.threadId` (local `task.create` / `thread.start`, never `forkedFrom`).
    public let parentThreadID: String?
    /// Full structured launch lineage from `ThreadCard.launchedBy` (same-machine and cross-machine).
    public let launchOrigin: ThreadLaunchOrigin?
    /// Manual sidebar organization override from `ThreadCard.organizedParentThreadId`.
    public let organizedParent: ThreadOrganizedParentOverride
    /// Host-projected child counts from `ThreadCard.children` (`running`, `total`, `needsYou`, `failed`, `done`).
    public let childCounts: ThreadChildCounts

    public var runState: ThreadRunState { status.runState }

    /// True when the lineage fields represent a hidden subagent or side chat
    /// (always excluded from top-level browse roots even if orphaned).
    public static func isHiddenLineageChild(
        sideChatOfThreadID: String?,
        lineageRelationship: String?,
        botWorkKind: String?
    ) -> Bool {
        if let sideChat = sideChatOfThreadID, !sideChat.isEmpty {
            return true
        }
        if lineageRelationship?.lowercased() == "subagent" {
            return botWorkKind?.lowercased() != "coding"
        }
        return false
    }

    /// True when the lineage fields represent an unpinned folded launched child
    /// (folds under its launcher when that launcher is in scope).
    public static func isFoldedLaunchedChild(
        isPinned: Bool,
        launchedBy: String?,
        launchedByVia: String?,
        launchedByEnvironmentID: String?,
        sideChatOfThreadID: String?,
        lineageRelationship: String?,
        botWorkKind: String?
    ) -> Bool {
        if let sideChat = sideChatOfThreadID, !sideChat.isEmpty {
            return false
        }
        if lineageRelationship?.lowercased() == "subagent" {
            return false
        }
        guard !isPinned, let launchedBy, !launchedBy.isEmpty else {
            return false
        }
        if launchedBy.lowercased() == "promotion" {
            return false
        }
        if launchedByVia != "delegate_task" {
            return true
        }
        return launchedByEnvironmentID.map { !$0.isEmpty } ?? false
    }

    private var effectiveLaunchedBy: String? {
        launchOrigin?.kind ?? launchedBy
    }

    private var effectiveLaunchedByVia: String? {
        launchOrigin?.via ?? launchedByVia
    }

    private var effectiveLaunchedByEnvironmentID: String? {
        launchOrigin?.environmentID ?? launchedByEnvironmentID
    }

    /// True when this thread is a hidden subagent or side chat (always excluded from top-level browse roots).
    public var isHiddenLineageChild: Bool {
        Self.isHiddenLineageChild(
            sideChatOfThreadID: sideChatOfThreadID,
            lineageRelationship: lineageRelationship,
            botWorkKind: botWorkKind
        )
    }

    /// True when this thread is an unpinned folded launched child (folds under its launcher when in scope).
    public var isFoldedLaunchedChild: Bool {
        if organizedParent == .detached {
            return false
        }
        if case .parent = organizedParent {
            return false
        }
        if let directParent = parentThreadID, !directParent.isEmpty {
            return false
        }
        return Self.isFoldedLaunchedChild(
            isPinned: isPinned,
            launchedBy: effectiveLaunchedBy,
            launchedByVia: effectiveLaunchedByVia,
            launchedByEnvironmentID: effectiveLaunchedByEnvironmentID,
            sideChatOfThreadID: sideChatOfThreadID,
            lineageRelationship: lineageRelationship,
            botWorkKind: botWorkKind
        )
    }

    /// True when this thread is a hidden subagent, side chat, or unpinned folded launched/organized child
    /// (not a top-level browse root).
    public var isFoldedChild: Bool {
        if isHiddenLineageChild {
            return true
        }
        if organizedParent == .detached {
            return false
        }
        if !isPinned, case .parent(let target) = organizedParent, !target.isEmpty {
            return true
        }
        if let directParent = parentThreadID, !directParent.isEmpty {
            return botWorkKind?.lowercased() != "coding"
        }
        return isFoldedLaunchedChild
    }

    /// True when this thread belongs in top-level browse root listings (excludes hidden subagents,
    /// side chats, and unpinned folded launched children).
    public var isTopLevelRoot: Bool {
        !isFoldedChild
    }

    /// True when this thread should appear as a top-level browse row when viewing `machineID` (`nil` = all machines).
    /// Keeps cross-machine folded launched children visible in their host machine's single-machine view when their
    /// launcher lives on another machine.
    public func isVisibleBrowseRoot(inMachineID machineID: String?) -> Bool {
        if isTopLevelRoot {
            return true
        }
        guard let machineID, !machineID.isEmpty,
              isFoldedLaunchedChild,
              let launcherEnv = effectiveLaunchedByEnvironmentID, !launcherEnv.isEmpty else {
            return false
        }
        return launcherEnv != machineID
    }

    /// Walks `sideChatOfThreadID` / `organizedParent` / `parentThreadID` / `lineageParentThreadID` / `launchOrigin`
    /// from a folded child to find its top-level root launcher in `byID` / `byScopedKey`, with cycle protection.
    /// Only uses `effectiveLaunchedByEnvironmentID` when traversing a `launchedBy` edge — never on `sideChatOfThreadID`,
    /// `organizedParent`, or local subagent `parentThreadID` / `lineageParentThreadID`.
    public static func rootLauncher(
        for child: ThreadSummary,
        byID: [String: ThreadSummary],
        byScopedKey: [String: ThreadSummary]
    ) -> ThreadSummary? {
        guard !child.isTopLevelRoot else { return nil }
        var visited: Set<String> = [child.id]
        var current = child
        while true {
            let parentRef: String?
            let isTraversingLaunchedByEdge: Bool
            if let sideChat = current.sideChatOfThreadID, !sideChat.isEmpty {
                parentRef = sideChat
                isTraversingLaunchedByEdge = false
            } else if !current.isPinned, case .parent(let organizedTarget) = current.organizedParent, !organizedTarget.isEmpty {
                parentRef = organizedTarget
                isTraversingLaunchedByEdge = false
            } else if let directParent = current.parentThreadID, !directParent.isEmpty {
                parentRef = directParent
                isTraversingLaunchedByEdge = false
            } else if let lineageParent = current.lineageParentThreadID, !lineageParent.isEmpty {
                parentRef = lineageParent
                let isLocalSubagent = current.lineageRelationship?.lowercased() == "subagent"
                isTraversingLaunchedByEdge = !isLocalSubagent && (current.effectiveLaunchedBy.map { !$0.isEmpty } ?? false)
            } else if let origin = current.launchOrigin, !origin.threadID.isEmpty {
                parentRef = origin.threadID
                isTraversingLaunchedByEdge = true
            } else {
                parentRef = nil
                isTraversingLaunchedByEdge = false
            }
            guard let parentRef else { return nil }
            let parentEnv: String
            if isTraversingLaunchedByEdge,
               let env = current.effectiveLaunchedByEnvironmentID, !env.isEmpty {
                parentEnv = env
            } else {
                parentEnv = current.machineID
            }
            let scopedKey = HostScopedThreadID.format(
                environmentID: parentEnv,
                threadID: HostScopedThreadID.rawThreadID(from: parentRef)
            )
            let directMatch = byID[parentRef].flatMap { candidate in
                (candidate.machineID == parentEnv || HostScopedThreadID.parse(parentRef) != nil) ? candidate : nil
            }
            guard let parent = byScopedKey[scopedKey] ?? directMatch else {
                return nil
            }
            guard visited.insert(parent.id).inserted else {
                return nil
            }
            if parent.isTopLevelRoot {
                return parent
            }
            current = parent
        }
    }

    /// The same thread under a new title (every other field kept).
    public func renamed(_ title: String) -> ThreadSummary {
        var copy = self
        copy.title = title
        return copy
    }

    /// The same thread pinned or unpinned (every other field kept).
    public func pinned(_ isPinned: Bool) -> ThreadSummary {
        var copy = self
        copy.isPinned = isPinned
        return copy
    }

    /// The same thread archived or restored; archiving also unpins it.
    public func archived(_ isArchived: Bool) -> ThreadSummary {
        var copy = self
        copy.isArchived = isArchived
        if isArchived { copy.isPinned = false }
        return copy
    }

    /// Returns a copy updating selected metadata fields while preserving lineage, launch, and child-count fields.
    public func copying(
        projectName: String? = nil,
        unreadCount: Int? = nil,
        isPinned: Bool? = nil,
        isArchived: Bool? = nil,
        projectTitle: String?? = nil,
        projectWorkspaceRoot: String?? = nil,
        providerID: String?? = nil
    ) -> ThreadSummary {
        ThreadSummary(
            id: id,
            title: title,
            projectName: projectName ?? self.projectName,
            machineName: machineName,
            previewText: previewText,
            runState: runState,
            unreadCount: unreadCount ?? self.unreadCount,
            isPinned: isPinned ?? self.isPinned,
            isArchived: isArchived ?? self.isArchived,
            isOwnedAgent: isOwnedAgent,
            machineID: machineID,
            status: status,
            projectID: projectID,
            projectTitle: projectTitle ?? self.projectTitle,
            projectWorkspaceRoot: projectWorkspaceRoot ?? self.projectWorkspaceRoot,
            updatedAt: updatedAt,
            lastPromptAt: lastPromptAt,
            providerID: providerID ?? self.providerID,
            botSession: botSession,
            botWorkKind: botWorkKind,
            launchedBy: launchedBy,
            launchedByVia: launchedByVia,
            launchedByEnvironmentID: launchedByEnvironmentID,
            lineageParentThreadID: lineageParentThreadID,
            lineageRelationship: lineageRelationship,
            sideChatOfThreadID: sideChatOfThreadID,
            parentThreadID: parentThreadID,
            launchOrigin: launchOrigin,
            organizedParent: organizedParent,
            childCounts: childCounts
        )
    }

    public init(
        id: String,
        title: String,
        projectName: String,
        machineName: String,
        previewText: String,
        runState: ThreadRunState,
        unreadCount: Int,
        isPinned: Bool,
        isArchived: Bool = false,
        isOwnedAgent: Bool = true,
        machineID: String = "",
        status: ThreadListStatus? = nil,
        projectID: String = "",
        projectTitle: String? = nil,
        projectWorkspaceRoot: String? = nil,
        updatedAt: Date? = nil,
        lastPromptAt: Date? = nil,
        providerID: String? = nil,
        botSession: Bool? = nil,
        botWorkKind: String? = nil,
        launchedBy: String? = nil,
        launchedByVia: String? = nil,
        launchedByEnvironmentID: String? = nil,
        lineageParentThreadID: String? = nil,
        lineageRelationship: String? = nil,
        sideChatOfThreadID: String? = nil,
        parentThreadID: String? = nil,
        launchOrigin: ThreadLaunchOrigin? = nil,
        organizedParent: ThreadOrganizedParentOverride = .unspecified,
        childCounts: ThreadChildCounts = .zero
    ) {
        self.id = id
        self.title = title
        self.projectName = projectName
        self.machineID = machineID.isEmpty ? machineName : machineID
        self.machineName = machineName
        self.previewText = previewText
        self.updatedAt = updatedAt
        self.lastPromptAt = lastPromptAt
        self.providerID = providerID
        self.status = status ?? ThreadListStatus(runState: runState)
        self.projectID = projectID
        self.projectTitle = projectTitle
        self.projectWorkspaceRoot = projectWorkspaceRoot
        self.unreadCount = unreadCount
        self.isPinned = isPinned
        self.isArchived = isArchived
        self.isOwnedAgent = isOwnedAgent
        self.botSession = botSession
        self.botWorkKind = botWorkKind
        self.launchedBy = launchedBy
        self.launchedByVia = launchedByVia
        self.launchedByEnvironmentID = launchedByEnvironmentID
        self.lineageParentThreadID = lineageParentThreadID
        self.lineageRelationship = lineageRelationship
        self.sideChatOfThreadID = sideChatOfThreadID
        self.parentThreadID = parentThreadID
        self.launchOrigin = launchOrigin
        self.organizedParent = organizedParent
        self.childCounts = childCounts
    }
}

public enum InboxDecisionKind: String, Sendable, Equatable, Codable {
    /// RN `DecisionItem` kinds (`apps/mobile/src/features/workspace/InboxTabScreen.tsx`).
    case approval
    case userInput
    case decision
    case handoff
    case secret
}

public struct InboxDecisionItem: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let threadID: String
    public let kind: InboxDecisionKind
    public let title: String
    public let summary: String
    /// Read by `WorkspaceViewModel.resolveDecision`. The Inbox tab does not prompt for it.
    public let requiresBiometricApproval: Bool
    /// The machine the request lives on (RN `DecisionItem.ref.environmentId` through `threadMachineKey`). The view
    /// names it from the workspace's machines; the client hands over the id, never a display label.
    public let machineID: String
    /// The title the request carried (RN `routing.threadTitle`); the workspace's own thread title wins.
    public let threadTitle: String?
    /// RN `routing.routedTo == "parent"`.
    public let routedToParent: Bool
    public let parentTitle: String?
    public let escalation: InboxEscalation?
    public let approval: InboxApprovalRequest?
    public let questions: [InboxQuestion]
    public let decision: InboxDurableDecision?
    public let handoff: InboxHandoffRequest?
    public let secret: InboxSecretRequest?
    /// RN `canOperateItem`: this connection may answer the request (InboxTabScreen.tsx:1307-1309).
    public let canOperate: Bool
    /// RN `isItemPaused`: the request is being re-checked before it can be answered (InboxTabScreen.tsx:1306).
    public let isPaused: Bool
    /// When the request opened (RN `DecisionItem.createdAt`); the queue is ordered by it.
    public let createdAt: Date?

    public init(
        id: String,
        threadID: String,
        kind: InboxDecisionKind,
        title: String,
        summary: String,
        requiresBiometricApproval: Bool,
        machineID: String,
        threadTitle: String? = nil,
        routedToParent: Bool = false,
        parentTitle: String? = nil,
        escalation: InboxEscalation? = nil,
        approval: InboxApprovalRequest? = nil,
        questions: [InboxQuestion] = [],
        decision: InboxDurableDecision? = nil,
        handoff: InboxHandoffRequest? = nil,
        secret: InboxSecretRequest? = nil,
        canOperate: Bool = true,
        isPaused: Bool = false,
        createdAt: Date? = nil
    ) {
        self.id = id
        self.threadID = threadID
        self.kind = kind
        self.title = title
        self.summary = summary
        self.requiresBiometricApproval = requiresBiometricApproval
        self.machineID = machineID
        self.threadTitle = threadTitle
        self.routedToParent = routedToParent
        self.parentTitle = parentTitle
        self.escalation = escalation
        self.approval = approval
        self.questions = questions
        self.decision = decision
        self.handoff = handoff
        self.secret = secret
        self.canOperate = canOperate
        self.isPaused = isPaused
        self.createdAt = createdAt
    }
}

public enum InboxDecisionAction: String, Sendable, Equatable {
    case approve
    /// RN "Allow session" (`ProviderApprovalDecision` `acceptForSession`, `PendingApprovalCard.tsx:48-52`).
    case approveForSession
    /// RN `acceptAlways`, a choice some providers offer (`packages/contracts/src/providerPolicy.ts:50-56`).
    case approveAlways
    case deny
    /// RN `cancel` ("Cancel", "Not now"): closes the request without declining it (`providerPolicy.ts:50-56`, `:117-121`).
    case cancel

    /// True for the choices that let the request go ahead.
    public var isApproval: Bool {
        switch self {
        case .approve, .approveForSession, .approveAlways: return true
        case .deny, .cancel: return false
        }
    }

    /// The `decision` the host's `runtime-request.respond` command carries for this choice
    /// (RN `respondToThreadApproval`, `packages/client-runtime/src/operations/commands.ts:927-938`).
    public var providerDecision: ThreadApprovalDecision {
        switch self {
        case .approve: return .accept
        case .approveForSession: return .acceptForSession
        case .approveAlways: return .acceptAlways
        case .deny: return .decline
        case .cancel: return .cancel
        }
    }

    /// The closed line a resolved request shows.
    public var resolutionLabel: String {
        switch self {
        case .approve, .approveForSession, .approveAlways: return "Approved"
        case .deny: return "Denied"
        case .cancel: return "Cancelled"
        }
    }
}

public struct LibrarySectionSummary: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let title: String
    public let subtitle: String
    public let sfSymbol: String
    public let itemCount: Int

    public init(
        id: String,
        title: String,
        subtitle: String,
        sfSymbol: String,
        itemCount: Int
    ) {
        self.id = id
        self.title = title
        self.subtitle = subtitle
        self.sfSymbol = sfSymbol
        self.itemCount = itemCount
    }
}

public struct WorkspaceSnapshot: Sendable, Equatable {
    public let accountInitials: String
    public let activeMachine: MachineSummary?
    public let machines: [MachineSummary]
    public let bots: [BotRosterItem]
    public let threads: [ThreadSummary]
    public let inboxItems: [InboxDecisionItem]
    public let librarySections: [LibrarySectionSummary]
    public let hasMoreThreads: Bool
    public let nextThreadsCursor: String?
    /// True while at least one connected host has not yet finished its initial bot roster sync
    /// (`cards_caught_up` / remote Pool Hub `list_bots`) and `bots` is still empty.
    public let isBotsSyncing: Bool

    /// Header capsule and dock dot. RN person-routed queue (`inboxBadge.ts` waiting count).
    public var needsYouCount: Int {
        inboxItems.filter { !$0.routedToParent }.count
    }

    public init(
        accountInitials: String,
        activeMachine: MachineSummary?,
        machines: [MachineSummary],
        bots: [BotRosterItem],
        threads: [ThreadSummary],
        inboxItems: [InboxDecisionItem],
        librarySections: [LibrarySectionSummary],
        hasMoreThreads: Bool = false,
        nextThreadsCursor: String? = nil,
        isBotsSyncing: Bool = false
    ) {
        self.accountInitials = accountInitials
        self.activeMachine = activeMachine
        self.machines = machines
        self.bots = bots
        self.threads = threads
        self.inboxItems = inboxItems
        self.librarySections = librarySections
        self.hasMoreThreads = hasMoreThreads
        self.nextThreadsCursor = nextThreadsCursor
        self.isBotsSyncing = isBotsSyncing
    }
}

public enum PairingMethodInput: Sendable, Equatable {
    case qrPayload(String)
    case pairingURI(String)
    case manualCode(String)
}

/// Render contract preferences for M2-A `GoatThreadFeedCore` (`UICollectionView` streaming cells).
public struct ThreadFeedRenderContract: Sendable, Equatable {
    public let prefersReconfigureItems: Bool
    public let usesDisplayLinkFrameBatching: Bool
    public let usesBottomAnchorWithoutScaleInversion: Bool

    public static let nativeDefault = ThreadFeedRenderContract(
        prefersReconfigureItems: true,
        usesDisplayLinkFrameBatching: true,
        usesBottomAnchorWithoutScaleInversion: true
    )
}
