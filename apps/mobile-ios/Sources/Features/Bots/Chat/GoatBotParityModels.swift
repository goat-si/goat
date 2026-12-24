import Foundation

// MARK: - Pool primary computer (packages/goat2-client/src/appState/poolBrain.ts)

/// `host_status.poolBrain.failover`: the primary computer sleeps, and another desktop answers meanwhile (or none can).
public struct GoatBotPoolFailover: Sendable, Equatable {
    /// Changes with every new brain lease, so a dismissal hides this failover only.
    public let id: String
    public let sleepingMachine: String
    public let answeredBy: String?

    public init(id: String, sleepingMachine: String, answeredBy: String?) {
        self.id = id
        self.sleepingMachine = sleepingMachine
        self.answeredBy = answeredBy
    }
}

/// `host_status.poolBrain` (`crates/goat2-contracts/src/pool_brain.rs`). Nil while the Pool is off.
public struct GoatBotPoolBrain: Sendable, Equatable {
    public let machine: String
    /// The primary computer the owner chose; nil is Auto.
    public let primarySet: String?
    /// The primary computer in effect; nil while it is not known.
    public let primary: String?
    public let answering: String?
    public let failover: GoatBotPoolFailover?
    /// The host reports a Pool owner, so the Hub moves by itself and pool_primary_set is refused (pool_brain.rs).
    public let isAutomaticHub: Bool

    public init(
        machine: String, primarySet: String? = nil, primary: String? = nil, answering: String? = nil,
        failover: GoatBotPoolFailover? = nil, isAutomaticHub: Bool = false
    ) {
        self.machine = machine
        self.primarySet = primarySet
        self.primary = primary
        self.answering = answering
        self.failover = failover
        self.isAutomaticHub = isAutomaticHub
    }

    init?(wire: Any?, isAutomaticHub: Bool = false) {
        guard let brain = wire as? [String: Any] else { return nil }
        let node = LiveGoatCoreClientBotSettingsStore.parseNodeID
        guard let machine = node(brain["machine"]) else { return nil }
        let notice = brain["failover"] as? [String: Any]
        let failover = notice.flatMap { notice -> GoatBotPoolFailover? in
            guard let id = LiveGoatCoreClientBotSettingsStore.nonEmpty(notice["id"]),
                  let sleeping = node(notice["sleepingMachine"]) else { return nil }
            return GoatBotPoolFailover(id: id, sleepingMachine: sleeping, answeredBy: node(notice["answeredBy"]))
        }
        self.init(
            machine: machine, primarySet: node(brain["primarySet"]), primary: node(brain["primary"]),
            answering: node(brain["answering"]), failover: failover, isAutomaticHub: isAutomaticHub
        )
    }

    /// Who answers for the main bot, and whether the primary computer is awake (`poolAvailability`).
    public enum Availability: Sendable, Equatable {
        /// The primary computer answers.
        case primary
        /// Another desktop answers and no failover is reported.
        case elsewhere
        /// The primary computer sleeps and another desktop answers.
        case standIn
        /// The primary computer sleeps and nobody can answer; messages wait.
        case waiting
        /// No desktop holds the brain yet.
        case starting
    }

    public var availability: Availability {
        if let failover { return failover.answeredBy == nil ? .waiting : .standIn }
        guard let answering else { return .starting }
        return answering == primary ? .primary : .elsewhere
    }

    public var answeringNow: String? { failover.map(\.answeredBy) ?? answering }
    public var primaryNow: String? { failover?.sleepingMachine ?? primary }

    /// This machine first, then online machines by name, plus the current primary even while it sleeps.
    public func choices(_ machines: [GoatBotPoolMachine]) -> [GoatBotPoolMachine] {
        var byID: [String: GoatBotPoolMachine] = [:]
        for machine in machines where machine.isOnline || machine.id == self.machine { byID[machine.id] = machine }
        for id in [machine, primarySet, primary].compactMap({ $0 }) where byID[id] == nil {
            byID[id] = GoatBotPoolMachine(id: id, name: machines.name(of: id), isOnline: id == machine)
        }
        return byID.values.sorted { lhs, rhs in
            if (lhs.id == machine) != (rhs.id == machine) { return lhs.id == machine }
            if lhs.isOnline != rhs.isOnline { return lhs.isOnline }
            let order = lhs.name.localizedCaseInsensitiveCompare(rhs.name)
            return order == .orderedSame ? lhs.id < rhs.id : order == .orderedAscending
        }
    }
}

public struct GoatBotPoolMachine: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let name: String
    public let isOnline: Bool

    public init(id: String, name: String, isOnline: Bool) {
        self.id = id
        self.name = name
        self.isOnline = isOnline
    }
}

public extension [GoatBotPoolMachine] {
    /// A machine the list does not hold shows its id.
    func name(of id: String) -> String { first { $0.id == id }?.name ?? id }
}

/// Where the owner is in changing the primary computer (`PoolPrimaryCard.tsx` Phase). A nil target is Auto.
public enum GoatBotPoolPhase: Sendable, Equatable {
    case idle
    case choosing
    case confirming(target: String?)
    case switching(target: String?, previous: String?)
    /// `seen` is the primary the host reported when the answer came. A later change made elsewhere ends this phase.
    case done(target: String?, previous: String?, seen: String?)
    case failed(target: String?, previous: String?, message: String?)

    /// The pick shown while it is asked, sent, refused or just done; nil when the host's own value shows.
    var pick: String?? {
        switch self {
        case .idle, .choosing: return nil
        case .confirming(let target), .switching(let target, _), .done(let target, _, _), .failed(let target, _, _): return .some(target)
        }
    }

    func reconciled(with current: String?) -> GoatBotPoolPhase {
        guard case .done(let target, let previous, let seen) = self, current != seen else { return self }
        return current == target ? .done(target: target, previous: previous, seen: current) : .idle
    }
}

// MARK: - Delegated approvals (MobileBotApprovals.tsx)

/// An approval a thread this chat started is waiting on. It comes from the inbox, so the child thread is never opened
/// or marked as seen.
public struct GoatBotChildApproval: Identifiable, Sendable, Equatable {
    /// The inbox item's id, which the answer names.
    public let id: String
    public let threadID: String
    public let approval: GoatBotApproval

    /// The inbox carries at most this many characters of a request (REQUEST_CONTEXT_MAX_CHARS, goat2-contracts limits.rs).
    static let inboxDetailLimit = 4_000

    public init(id: String, threadID: String, approval: GoatBotApproval) {
        self.id = id
        self.threadID = threadID
        self.approval = approval
    }

    /// The host refuses an answer to a cut request from the inbox. Trimming can take a few characters off the cut text.
    static func isCut(_ detail: String, canOperate: Bool) -> Bool {
        let length = detail.unicodeScalars.count
        return length >= inboxDetailLimit || (!canOperate && length >= inboxDetailLimit - 64)
    }

    init?(item: InboxDecisionItem, title: String) {
        guard item.kind == .approval, let request = item.approval else { return nil }
        // The inbox carries no choices, so its parser fills in defaults. A lasting grant is one the request may not offer
        // or may mean more by, so only the thread itself offers that.
        let choices = request.options == InboxApprovalRequest.defaultOptions
            ? request.options.filter { $0.decision != .acceptForSession } : request.options
        let detail = request.detail ?? item.summary
        let isCut = Self.isCut(detail, canOperate: item.canOperate)
        let reasons = [request.reason ?? (item.summary == detail ? nil : item.summary), request.externalSendWarning].compactMap { $0 }
        self.init(id: item.id, threadID: item.threadID, approval: GoatBotApproval(
            requestID: item.id,
            threadTitle: title,
            requestKind: .command,
            appName: request.appName ?? item.title,
            detail: detail,
            reason: reasons.isEmpty ? nil : reasons.joined(separator: "\n"),
            options: choices.compactMap { option in
                GoatBotApprovalDecision(rawValue: option.decision.rawValue).map { GoatBotApprovalOption(decision: $0, label: option.label) }
            },
            responseCapability: request.isLive || isCut ? .live : .notResumable,
            canOperate: item.canOperate && !item.isPaused && !isCut,
            isCut: isCut
        ))
    }
}

/// Which threads a chat started, itself or through the workers it started (RN `childThreadInputsAtom`).
struct GoatBotThreadLineage {
    private let threads: [String: ThreadSummary]
    /// The computers whose thread ids the chat's id belongs to; nil accepts any.
    private let homes: Set<String>?

    init(_ threads: [ThreadSummary], homes: Set<String>? = nil) {
        self.threads = Dictionary(threads.map { (Self.key($0.machineID, $0.id), $0) }, uniquingKeysWith: { first, _ in first })
        self.homes = homes
    }

    private static func key(_ machineID: String, _ threadID: String) -> String {
        HostScopedThreadID.format(environmentID: machineID, threadID: HostScopedThreadID.rawThreadID(from: threadID))
    }

    func isStarted(_ thread: ThreadSummary, by chatIDs: Set<String>) -> Bool {
        func isChat(_ threadID: String, on machineID: String) -> Bool {
            chatIDs.contains(HostScopedThreadID.rawThreadID(from: threadID)) && homes?.contains(machineID) != false
        }
        var current = thread
        var seen: Set<String> = []
        while seen.insert(current.id).inserted {
            if let origin = current.launchOrigin, isChat(origin.threadID, on: origin.environmentID ?? current.machineID) { return true }
            guard let parent = current.parentThreadID else { return false }
            if isChat(parent, on: current.machineID) { return true }
            guard let next = threads[Self.key(current.machineID, parent)] else { return false }
            current = next
        }
        return false
    }
}

// MARK: - Live state

/// A computer the main bot can move to while its own is offline.
public struct GoatBotHomeMove: Sendable, Equatable {
    public let environmentID: String
    public let label: String

    public init(environmentID: String, label: String) {
        self.environmentID = environmentID
        self.label = label
    }
}

/// What the host last said about the bot beyond its chat log. Every value is read from pushed state.
public struct GoatBotParityState: Sendable, Equatable {
    /// The main bot's Pool; nil for a member bot or while the Pool is off.
    public var pool: GoatBotPoolBrain?
    public var machines: [GoatBotPoolMachine] = []
    public var childApprovals: [GoatBotChildApproval] = []
    /// Messages are queued on the host and no run is reading them.
    public var isQueueHeld = false
    /// A Stop the computer is waiting on, from any device.
    var runStop: GoatBotStopState = .idle
    /// The chat gathers follow-ups instead of steering or queueing them (ThreadCard.followUpMode "collect").
    var collectsFollowUps = false
    /// The bot's model when its computer no longer offers it.
    public var unavailableModel: String?
    public var isHomeOffline = false
    /// It is offline and being reached.
    var isHomeConnecting = false
    public var homeMove: GoatBotHomeMove?
    public var canEditMember = false
    /// This phone may approve and send draft replies.
    public var canSendDrafts = false
    /// The bot has a conversation of its own on a computer with boards.
    var offersBoard = false
    /// The main bot's briefing as its computer last pushed it, for its own conversation only.
    var briefing: GoatBotBriefingPush?

    public init() {}
}

// MARK: - Proactive draft replies (crates/goat2-contracts/src/proactive.rs)

public struct GoatBotProactiveDraft: Sendable, Equatable, Identifiable {
    public let id: String
    public let platform: String
    public let channelName: String
    public let authorLabel: String
    public let sourceExcerpt: String
    public let text: String
    public let status: String

    public init(
        id: String, platform: String = "", channelName: String = "", authorLabel: String = "",
        sourceExcerpt: String = "", text: String = "", status: String = "pending"
    ) {
        self.id = id
        self.platform = platform
        self.channelName = channelName
        self.authorLabel = authorLabel
        self.sourceExcerpt = sourceExcerpt
        self.text = text
        self.status = status
    }

    init?(wire draft: [String: Any]) {
        let text = LiveGoatCoreClientBotSettingsStore.nonEmpty
        guard let id = text(draft["id"]) else { return nil }
        self.init(
            id: id, platform: text(draft["platform"]) ?? "", channelName: text(draft["channelName"]) ?? "",
            authorLabel: text(draft["authorLabel"]) ?? "", sourceExcerpt: text(draft["sourceExcerpt"]) ?? "",
            text: (draft["draftText"] as? String) ?? "", status: text(draft["status"]) ?? "pending"
        )
    }

    public var canReply: Bool { status != "sent" && status != "discarded" }
}

/// The host's one-time approval for sending one draft to one place.
public struct GoatBotDraftChallenge: Sendable, Equatable {
    public let draftID: String
    public let nonce: String
    public let channelID: String
    public let threadTS: String?

    public init(draftID: String, nonce: String, channelID: String, threadTS: String?) {
        self.draftID = draftID
        self.nonce = nonce
        self.channelID = channelID
        self.threadTS = threadTS
    }

    init?(wire: Any?) {
        let text = LiveGoatCoreClientBotSettingsStore.nonEmpty
        guard let challenge = wire as? [String: Any], let draftID = text(challenge["draftId"]),
              let nonce = text(challenge["approvalNonce"]), let channelID = text(challenge["channelId"]) else { return nil }
        self.init(draftID: draftID, nonce: nonce, channelID: channelID, threadTS: text(challenge["threadTs"]))
    }
}

/// The open draft reply. Nothing is sent until the person taps Send on the text they see.
public struct GoatBotDraftReply: Sendable, Equatable, Identifiable {
    public var id: String { draft.id }
    public let draft: GoatBotProactiveDraft
    public let sourceLabel: String
    public var text: String
    public var challenge: GoatBotDraftChallenge?
    public var isPreparing = false
    public var isSending = false
    public var error: String?

    public init(draft: GoatBotProactiveDraft, sourceLabel: String) {
        self.draft = draft
        self.sourceLabel = sourceLabel
        text = draft.text
    }

    public var channel: String {
        if !draft.channelName.isEmpty { return draft.channelName }
        return challenge?.channelID ?? sourceLabel
    }

    public var canSend: Bool {
        challenge != nil && !isPreparing && !isSending && !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }
}

// MARK: - Member editor (MobileBotEditSheet.tsx, MobileBotProfileSheet.tsx)

public struct GoatBotMemberProfile: Sendable, Equatable {
    public static let defaultRuntimeMode = "full-access"
    public static let defaultColor = "#64748B"

    public var name: String
    public var shape: String
    public var color: String
    public var imagePath: String?
    public var imageCrop: String
    public var purpose: String
    public var instructions: String
    public var runtimeMode: String
    public var finalConfirm: Bool
    /// The machine new work starts on; nil leaves it to the app's default.
    public var workMachineID: String?
    /// Quick messages may run on a faster model (`fastRouting.enabled`).
    public var fastReplies: Bool

    public init(
        name: String, shape: String = "round", color: String = GoatBotMemberProfile.defaultColor, imagePath: String? = nil,
        imageCrop: String = "circle", purpose: String = "", instructions: String = "",
        runtimeMode: String = GoatBotMemberProfile.defaultRuntimeMode, finalConfirm: Bool = false, workMachineID: String? = nil,
        fastReplies: Bool = false
    ) {
        self.name = name
        self.shape = shape
        self.color = color
        self.imagePath = imagePath
        self.imageCrop = imageCrop
        self.purpose = purpose
        self.instructions = instructions
        self.runtimeMode = runtimeMode
        self.finalConfirm = finalConfirm
        self.workMachineID = workMachineID
        self.fastReplies = fastReplies
    }

    init(wire profile: [String: Any]) {
        let text = LiveGoatCoreClientBotSettingsStore.nonEmpty
        let face = profile["face"] as? [String: Any]
        self.init(
            name: text(profile["name"]) ?? "", shape: text(face?["shape"]) ?? "round",
            color: text(face?["color"]) ?? Self.defaultColor, imagePath: text(face?["imageUrl"]),
            imageCrop: text(face?["imageCrop"]) ?? "circle", purpose: text(profile["purpose"]) ?? "",
            instructions: text(profile["instructions"]) ?? "", runtimeMode: text(profile["runtimeMode"]) ?? Self.defaultRuntimeMode,
            finalConfirm: (profile["finalConfirm"] as? Bool) ?? false, workMachineID: text(profile["defaultWorkMachineId"]),
            fastReplies: LiveGoatCoreClient.fastRepliesOn(profile["fastRouting"])
        )
    }

    /// The `update_bot` fields that differ from `saved`. An untouched field is left out, so this never reverts an edit
    /// made on another device.
    func changes(from saved: GoatBotMemberProfile) -> [String: Any] {
        func trimmed(_ text: String) -> String { text.trimmingCharacters(in: .whitespacesAndNewlines) }
        var fields: [String: Any] = [:]
        if trimmed(name) != saved.name { fields["name"] = trimmed(name) }
        if trimmed(purpose) != saved.purpose { fields["purpose"] = trimmed(purpose) }
        if instructions != saved.instructions { fields["instructions"] = instructions }
        if runtimeMode != saved.runtimeMode { fields["runtimeMode"] = runtimeMode }
        if finalConfirm != saved.finalConfirm { fields["finalConfirm"] = finalConfirm }
        if workMachineID != saved.workMachineID { fields["defaultWorkMachineId"] = workMachineID.map { $0 as Any } ?? NSNull() }
        if (shape, color, imagePath, imageCrop) != (saved.shape, saved.color, saved.imagePath, saved.imageCrop) {
            var face: [String: Any] = ["shape": shape, "color": color, "goat": false]
            if let imagePath {
                face["imageUrl"] = imagePath
                face["imageCrop"] = imageCrop
            }
            fields["face"] = face
        }
        return fields
    }
}

/// A member bot as the editor opened it.
public struct GoatBotMemberEditorSource: Sendable, Equatable {
    public let profile: GoatBotMemberProfile
    public let environmentID: String
    public let machines: [GoatBotPoolMachine]
    /// The host keeps a work machine per bot (`host_status.executionMachineDefaults`).
    public let canChooseMachine: Bool
    /// The host keeps fast replies (`host_status.botTurnEconomy`).
    public let canSetFastReplies: Bool

    public init(
        profile: GoatBotMemberProfile, environmentID: String, machines: [GoatBotPoolMachine], canChooseMachine: Bool,
        canSetFastReplies: Bool = false
    ) {
        self.profile = profile
        self.environmentID = environmentID
        self.machines = machines
        self.canChooseMachine = canChooseMachine
        self.canSetFastReplies = canSetFastReplies
    }
}

// MARK: - html.render pages (GoatBotHtmlRender.tsx)

public struct GoatBotHtmlRenderRef: Sendable, Equatable, Hashable {
    public let attachmentID: String
    public let title: String
    public let height: Double?

    public init(attachmentID: String, title: String, height: Double?) {
        self.attachmentID = attachmentID
        self.title = title
        self.height = height
    }

    /// The page a finished tool call left behind (`outputMeta.htmlRender`). A failed call leaves none.
    init?(completedItem item: [String: Any]) {
        let output = item["outputMeta"] as? [String: Any]
        guard item["status"] as? String == "completed", output?["isError"] as? Bool != true, item["isError"] as? Bool != true,
              let render = output?["htmlRender"] as? [String: Any],
              let attachmentID = LiveGoatCoreClientBotSettingsStore.nonEmpty(render["attachmentId"]) else { return nil }
        self.init(
            attachmentID: attachmentID, title: LiveGoatCoreClientBotSettingsStore.nonEmpty(render["title"]) ?? "HTML",
            height: (render["height"] as? NSNumber)?.doubleValue
        )
    }
}
