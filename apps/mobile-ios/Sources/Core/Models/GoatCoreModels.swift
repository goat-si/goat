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

    public var errorDescription: String? { description(locale: nil) }

    func description(locale: Locale?) -> String {
        switch self {
        case .coreBindingNotAttached(let operation):
            return "GOAT native core bridge is not attached for \(operation). Link M1-INT UniFFI + M2-A GoatMobileKit to connect."
        case .environmentOffline(let environmentID):
            let name = GoatMachineNameDirectory.shared.name(for: environmentID)
            return name.map { GoatL10n.sourceText("\($0) is offline.", locale: locale) } ?? GoatL10n.sourceText("This machine is offline.", locale: locale)
        case .authExpired(let environmentID):
            let name = GoatMachineNameDirectory.shared.name(for: environmentID)
            return name.map { GoatL10n.sourceText("Your session with \($0) expired. Pair again or sign in to reconnect.", locale: locale) }
                ?? GoatL10n.sourceText("Your session with this machine expired. Pair again or sign in to reconnect.", locale: locale)
        case .invalidPairingInput(let reason):
            return reason
        case .rpcFailure(let message):
            return GoatCoreErrorText.shown(message, locale: locale)
        case .transportBackpressure:
            return GoatL10n.sourceText(GoatCoreErrorText.connectionBusy, locale: locale)
        case .mcpAppRefused(let reason):
            // RN `McpAppRequestError.message` (`packages/contracts/src/mcpApps.ts:78-93`); an unknown reason reads as a failed request.
            switch reason {
            case "not-an-app": return GoatL10n.sourceText("This tool call has no MCP app.", locale: locale)
            case "provider-unsupported": return GoatL10n.sourceText("This thread's provider cannot run MCP app requests.", locale: locale)
            case "session-stopped":
                return GoatL10n.sourceText("The app's thread is not running. Send a message in the thread that created it to use the app again.", locale: locale)
            case "tool-not-callable": return GoatL10n.sourceText("This app cannot call that tool.", locale: locale)
            case "unsupported-content": return GoatL10n.sourceText("Only text and structured content are supported.", locale: locale)
            default: return GoatL10n.sourceText("The app's MCP server request failed.", locale: locale)
            }
        case .remoteOutdated:
            return GoatL10n.sourceText("The remote machine needs an update.", locale: locale)
        }
    }

    /// Formats any error (including raw UniFFI `GoatClientCore.FfiNativeClientError.*` debug strings)
    /// into a clean, user-facing message that never exposes internal Swift enum or Rust subsystem names.
    public static func userFacingMessage(for error: any Error, fallback: String? = nil) -> String {
        userFacingMessage(for: error, fallback: fallback, locale: nil)
    }

    static func userFacingMessage(for error: any Error, fallback: String? = nil, locale: Locale?) -> String {
        if let coreError = error as? GoatCoreError {
            if case .rpcFailure(let message) = coreError {
                return sanitizeErrorText(message, fallback: fallback, locale: locale)
            }
            let desc = coreError.description(locale: locale).trimmingCharacters(in: .whitespacesAndNewlines)
            return desc.isEmpty ? fallback ?? GoatL10n.sourceText(GoatCoreErrorText.somethingWentWrong, locale: locale) : desc
        }
        let localized = error.localizedDescription.trimmingCharacters(in: .whitespacesAndNewlines)
        let described = String(describing: error).trimmingCharacters(in: .whitespacesAndNewlines)
        // Prefer `described` when `localizedDescription` is Apple's generic NSCocoaErrorDomain wrapper.
        let raw = (localized.isEmpty || localized.contains("The operation couldn’t be completed") || localized.contains("The operation couldn't be completed"))
            ? described
            : localized
        return sanitizeErrorText(raw, fallback: fallback, locale: locale)
    }

    /// Sanitizes an error string so raw UniFFI / Rust transport diagnostics never reach user alerts.
    public static func sanitizeErrorText(_ raw: String, fallback: String? = nil) -> String {
        sanitizeErrorText(raw, fallback: fallback, locale: nil)
    }

    static func sanitizeErrorText(_ raw: String, fallback: String? = nil, locale: Locale?) -> String {
        let fallback = fallback ?? GoatL10n.sourceText(GoatCoreErrorText.somethingWentWrong, locale: locale)
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return fallback }
        let lower = trimmed.lowercased()

        if lower.contains("outbound queue full") || lower.contains("backpressure") {
            return GoatL10n.sourceText(GoatCoreErrorText.connectionBusy, locale: locale)
        }
        if lower.contains("not_authorized") || lower.contains("unauthorized") || lower.contains("4401") || lower.contains("auth expired") {
            return GoatL10n.sourceText(GoatCoreErrorText.sessionExpired, locale: locale)
        }
        if lower.contains("timed out") || lower.contains("timeout") || lower.contains("deadline") {
            return GoatL10n.sourceText(GoatCoreErrorText.requestTimedOut, locale: locale)
        }
        if lower.contains("socket closed") || lower.contains("node offline") || lower.contains("4404") || lower.contains("not connected") {
            return GoatL10n.sourceText(GoatCoreErrorText.machineOffline, locale: locale)
        }

        let isRawBridgeError = trimmed.contains("FfiNativeClientError")
            || trimmed.contains("GoatClientCore.")
            || trimmed.contains("SubsystemFailed(")
            || trimmed.contains("FfiRpcError")
            || trimmed.contains("PenTransportError")
            || trimmed.contains("The operation couldn’t be completed")
            || trimmed.contains("The operation couldn't be completed")
        if isRawBridgeError {
            // Korean says that the connection failed, whatever the caller's fallback is.
            return GoatL10n.isKoreanLocale(locale ?? GoatL10n.activeLocale)
                ? "일시적인 연결 오류가 발생했습니다. 잠시 후 다시 시도해 주세요."
                : fallback
        }
        return GoatCoreErrorText.shown(trimmed, locale: locale)
    }

    /// True when an error represents transient Pen outbound queue backpressure (safe to retry with brief backoff).
    public static func isTransportBackpressure(_ error: any Error) -> Bool {
        if let coreError = error as? GoatCoreError, case .transportBackpressure = coreError {
            return true
        }
        let combined = "\(error.englishDescription) \(String(describing: error))".lowercased()
        return combined.contains("outbound queue full")
            || combined.contains("backpressure")
            || combined.contains("connection is busy")
    }
}

/// The names of the machines the app shows, for text made where only an id is at hand. An id never reaches the screen.
public final class GoatMachineNameDirectory: @unchecked Sendable {
    public static let shared = GoatMachineNameDirectory()
    private let lock = NSLock()
    private var namesByID: [String: String] = [:]

    public init() {}

    public func update(_ machines: [MachineSummary]) {
        let names = machines.compactMap { machine -> (String, String)? in
            let name = machine.name.trimmingCharacters(in: .whitespacesAndNewlines)
            return name.isEmpty || name == machine.id ? nil : (machine.id, name)
        }
        lock.withLock { namesByID = Dictionary(names, uniquingKeysWith: { first, _ in first }) }
    }

    /// The machine's name, or nil when it is unknown. Some callers pass a name they already looked up: it is a known one, or
    /// it has a space, which no machine id has.
    public func name(for machine: String) -> String? {
        let known = lock.withLock { namesByID[machine] ?? (namesByID.values.contains(machine) ? machine : nil) }
        return known ?? (machine.trimmingCharacters(in: .whitespacesAndNewlines).contains(" ") ? machine : nil)
    }
}

/// What a thread without a title is called. Its id means nothing to a person.
public enum GoatThreadTitle {
    public static var untitled: String {
        MobileFeatureL10n.string(.threadsUntitled)
    }

    public static func display(_ title: String?) -> String {
        // The projections give a thread without a title this English one.
        guard let title = title?.trimmingCharacters(in: .whitespacesAndNewlines), !title.isEmpty,
              title != "Untitled thread" else { return untitled }
        return title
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
    /// True for machines directly paired with this device; false for unpaired fleet peers learned via a hub.
    public let isDirectPaired: Bool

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
        runningCount: Int? = nil,
        isDirectPaired: Bool = true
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
        self.isDirectPaired = isDirectPaired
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
    /// Every chat of the bot by raw thread id, its session thread first.
    public var chatThreadIDs: [String] = []
    /// Its closed chats that the computer still lists. Bot Chat cannot show them.
    var closedChatThreadIDs: [String] = []
    /// What the face says about the bot's conversation and workers. Nil when the computer did not send it.
    public internal(set) var faceFacts: BotFaceFacts?
    /// Whether its computer calls it the main bot. Nil when a saved roster does not say.
    public var isMain: Bool?
    /// When its session or an open chat last had a message or a run. Bots are listed by it, newest first.
    public var lastActivityAt: Date?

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
        face: BotFaceDescriptor? = nil,
        faceFacts: BotFaceFacts? = nil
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
        self.faceFacts = faceFacts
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
    /// The computer sent only a part of the request, or did not say what an approval is for.
    public let isIncomplete: Bool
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
        isIncomplete: Bool = false,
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
        self.isIncomplete = isIncomplete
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
    /// Computers of the last launch that no hub has listed yet in this one, while a hub still has to answer. They are not in
    /// `machines`, and they are not gone.
    public let awaitedMachineIDs: Set<String>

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
        isBotsSyncing: Bool = false,
        awaitedMachineIDs: Set<String> = []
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
        self.awaitedMachineIDs = awaitedMachineIDs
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
