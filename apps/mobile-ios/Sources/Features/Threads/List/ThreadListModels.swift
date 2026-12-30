import Foundation

/// Per-thread list state the Threads tab needs beyond `ThreadSummary`: the RN `EnvironmentThreadShell`
/// fields that drive shelves, swipes and menus (`threadListV2.ts:432-600`, `thread-list-v2-items.tsx:643-860`).
public struct ThreadListLifecycle: Sendable, Equatable {
    /// RN `threadListV2Settled`: settled by the person or by auto-settle.
    public var settled: Bool
    /// The person brought the thread back from Settled, so it stays above the shelf while it is idle.
    public var isKeptActive = false
    /// A read of this thread is kept until its computer takes it, also while that one is away.
    var keepsReads = false
    public var snoozedUntil: Date?
    /// RN inbox `isWorking`: sent and waiting for the agent, listed on the Working shelf.
    public var isWorking: Bool
    /// RN `canSnooze`: no open request and no queued run.
    public var canSnooze: Bool
    public var branch: String?
    /// Set when the thread runs on another machine (RN `source.remoteMachine`).
    public var remoteMachineName: String?
    /// RN `AuthOrchestrationOperateScope` on the thread's environment.
    public var canOperate: Bool
    /// RN `canMarkThreadUnread`: visited after a completed run with nothing unseen.
    public var canMarkUnread: Bool
    /// RN `canTurnThreadIntoProject`.
    public var canTurnIntoProject: Bool
    /// RN disables Turn into project while the run cannot be archived (`threadCanArchive`).
    public var turnIntoProjectBlocked: Bool
    /// RN `autoSettleDisabledAt != null`.
    public var autoSettleDisabled: Bool
    /// RN status "input" (a pending user-input request): Priority rank 0 like an approval.
    public var needsInput: Bool
    /// RN `hasChildAttention`: a launched child asks for a person. Priority rank 0.
    public var hasChildAttention: Bool
    /// RN status "waiting" (idle runtime or a run blocked on another thread). Priority rank 1.
    public var isWaiting: Bool
    /// RN `isThreadWoke`: a snooze ended and the person has not looked since. Priority rank 2.
    public var isWoke: Bool
    /// A send is queued (RN `queuedThreadKeys`): a settled thread stays listed as active.
    public var hasQueuedSend: Bool
    /// RN `threadRaisedHandWhileSnoozed`: a request arrived while snoozed, so the snooze no longer holds.
    public var raisedHandWhileSnoozed: Bool
    /// RN `triageOnly`: the host has not answered whether this connection may operate the thread, so only
    /// settle, snooze and their undo are offered (`thread-list-v2-items.tsx:118,603-606,967,1476-1479`).
    public var operateScopePending: Bool

    public init(
        settled: Bool = false,
        snoozedUntil: Date? = nil,
        isWorking: Bool = false,
        canSnooze: Bool = true,
        branch: String? = nil,
        remoteMachineName: String? = nil,
        canOperate: Bool = true,
        canMarkUnread: Bool = false,
        canTurnIntoProject: Bool = false,
        turnIntoProjectBlocked: Bool = false,
        autoSettleDisabled: Bool = false,
        needsInput: Bool = false,
        hasChildAttention: Bool = false,
        isWaiting: Bool = false,
        isWoke: Bool = false,
        hasQueuedSend: Bool = false,
        raisedHandWhileSnoozed: Bool = false,
        operateScopePending: Bool = false
    ) {
        self.settled = settled
        self.snoozedUntil = snoozedUntil
        self.isWorking = isWorking
        self.canSnooze = canSnooze
        self.branch = branch
        self.remoteMachineName = remoteMachineName
        self.canOperate = canOperate
        self.canMarkUnread = canMarkUnread
        self.canTurnIntoProject = canTurnIntoProject
        self.turnIntoProjectBlocked = turnIntoProjectBlocked
        self.autoSettleDisabled = autoSettleDisabled
        self.needsInput = needsInput
        self.hasChildAttention = hasChildAttention
        self.isWaiting = isWaiting
        self.isWoke = isWoke
        self.hasQueuedSend = hasQueuedSend
        self.raisedHandWhileSnoozed = raisedHandWhileSnoozed
        self.operateScopePending = operateScopePending
    }

    /// RN `wokeAt`: when the snooze ended, the time a Woke dismiss visits at. Nil when the client does not send it.
    public var wokeAt: Date?
    /// The person marked the thread unread on this phone (`ThreadManualUnreadMarks`).
    public var isMarkedUnread = false
    /// Host reports auto-review active on this thread card; silent (`false`) by default (`PHIL-02`).
    public var autoReviewActive = false

    public var isRemote: Bool { remoteMachineName != nil }
}

/// Per-machine host capabilities RN reads from `threadListEnvironmentsAtom` (`HomeScreen.tsx:476-488`).
public struct ThreadListCapabilities: OptionSet, Sendable, Hashable {
    public let rawValue: Int
    public init(rawValue: Int) { self.rawValue = rawValue }

    public static let settlement = ThreadListCapabilities(rawValue: 1 << 0)
    public static let snooze = ThreadListCapabilities(rawValue: 1 << 1)
    public static let pinning = ThreadListCapabilities(rawValue: 1 << 2)
    public static let pinReorder = ThreadListCapabilities(rawValue: 1 << 3)
    public static let activeReorder = ThreadListCapabilities(rawValue: 1 << 4)
    public static let autoSettleOptOut = ThreadListCapabilities(rawValue: 1 << 5)
    public static let titleRegeneration = ThreadListCapabilities(rawValue: 1 << 6)
    /// RN `remoteThreadCommandsCapability`: the host forwards pin, settle, snooze and rename to other machines.
    public static let remoteThreadCommands = ThreadListCapabilities(rawValue: 1 << 7)
    /// `HostStatus.remoteDeleteArchive`: the host forwards archive and delete to other machines.
    public static let remoteDeleteArchive = ThreadListCapabilities(rawValue: 1 << 8)

    /// What a host is known to support when its client reports nothing: pinning, because
    /// `GoatCoreClientProtocol.setThreadPinned` exists. RN lists such a host on its legacy branch
    /// (no settlement, no snooze).
    public static let baseline: ThreadListCapabilities = [.pinning]
}

/// A snooze preset row: RN `resolveSnoozePresets` output (`label` and `whenLabel`, `threadListV2.ts:96-103`).
public struct ThreadListSnoozePreset: Sendable, Equatable, Identifiable {
    public let id: String
    public let label: String
    public let whenLabel: String
    public let until: Date
    /// Set for a duration, which counts from the pick and not from when the menu was built.
    public let minutes: Int?

    public init(id: String, label: String, whenLabel: String, until: Date, minutes: Int? = nil) {
        self.id = id
        self.label = label
        self.whenLabel = whenLabel
        self.until = until
        self.minutes = minutes
    }
}

/// Thread list calls `GoatCoreClientProtocol` lacks. Pin, archive and stop always exist there.
public enum ThreadListCall: String, CaseIterable, Sendable, Hashable {
    case settle
    case unsettle
    case snooze
    case unsnooze
    case rename
    case delete
    case markUnread
    case markRead
    case move
    case autoSettle
    case turnIntoProject
    case regenerateTitle
}

public enum ThreadListMoveDirection: String, Sendable {
    case up
    case down
}

/// Everything `ThreadListActionsClient.loadThreadListLifecycle(threadIDs:)` reports.
public struct ThreadListLifecycleSnapshot: Sendable, Equatable {
    public var lifecycles: [String: ThreadListLifecycle]
    public var capabilities: [String: ThreadListCapabilities]
    public var snoozePresets: [String: [ThreadListSnoozePreset]]
    public var calls: Set<ThreadListCall>
    /// Per machine: true keeps deleted threads 7 days, false deletes permanently; absent is unknown.
    public var softDeleteReceipts: [String: Bool]
    /// The host's `pinOrderKey` of each pinned thread that has one, by thread id. Pinned rows sort by it (unkeyed after),
    /// as the web sidebar does (`sortPinnedThreadsByOrderKey`, `ThreadSidebarProjectsView.tsx`).
    public var pinOrderKeys: [String: String]
    /// Projects with unread threads as their hosts count them, also threads that the phone does not hold.
    var unreadProjects: [CountedGroup] = []

    public init(
        lifecycles: [String: ThreadListLifecycle] = [:],
        capabilities: [String: ThreadListCapabilities] = [:],
        snoozePresets: [String: [ThreadListSnoozePreset]] = [:],
        calls: Set<ThreadListCall> = [],
        softDeleteReceipts: [String: Bool] = [:],
        pinOrderKeys: [String: String] = [:]
    ) {
        self.lifecycles = lifecycles
        self.capabilities = capabilities
        self.snoozePresets = snoozePresets
        self.calls = calls
        self.softDeleteReceipts = softDeleteReceipts
        self.pinOrderKeys = pinOrderKeys
    }

    init(
        lifecycles: [String: ThreadListLifecycle], capabilities: [String: ThreadListCapabilities], snoozePresets: [String: [ThreadListSnoozePreset]],
        calls: Set<ThreadListCall>, softDeleteReceipts: [String: Bool], pinOrderKeys: [String: String], unreadProjects: [CountedGroup]
    ) {
        self.init(lifecycles: lifecycles, capabilities: capabilities, snoozePresets: snoozePresets, calls: calls,
                  softDeleteReceipts: softDeleteReceipts, pinOrderKeys: pinOrderKeys)
        self.unreadProjects = unreadProjects
    }

    /// A client without `ThreadListActionsClient`: no lifecycle, no extra calls.
    public static let empty = ThreadListLifecycleSnapshot()

    public func lifecycle(for threadID: String) -> ThreadListLifecycle {
        lifecycles[threadID] ?? ThreadListLifecycle()
    }

    public func capabilities(forMachine machineID: String) -> ThreadListCapabilities {
        capabilities[machineID] ?? .baseline
    }

    /// Whether the thread sleeps now. A request that arrived since then wakes it.
    func isSnoozed(_ thread: ThreadSummary, now: Date) -> Bool {
        let life = lifecycle(for: thread.id)
        return capabilities(forMachine: thread.machineID).contains(.snooze) && !life.raisedHandWhileSnoozed && (life.snoozedUntil.map { $0 > now } ?? false)
    }

    public func presets(forMachine machineID: String) -> [ThreadListSnoozePreset] {
        snoozePresets[machineID] ?? []
    }
}

/// The three collapsible shelves (`thread-list-v2-shelf-header.tsx:13-24`).
public enum ThreadListShelf: String, Sendable, CaseIterable {
    case working = "Working"
    case snoozed = "Snoozed"
    case settled = "Settled"

    public func localizedTitle(locale: Locale = GoatL10n.activeLocale) -> String {
        switch self {
        case .working:
            return MobileFeatureL10n.string(.threadsShelfWorking, locale: locale)
        case .snoozed:
            return MobileFeatureL10n.string(.threadsShelfSnoozed, locale: locale)
        case .settled:
            // Web's name (sidebar.list.threads): idle threads stand here too, which nobody settled.
            return GoatL10n.string(.threadsTitle, locale: locale)
        }
    }

    /// What VoiceOver reads for the shelf's header.
    func countLabel(_ count: Int, isAtLeast: Bool = false, locale: Locale) -> String {
        switch self {
        case .working:
            count == 1 ? GoatL10n.sourceText("\(count) working thread", locale: locale) : GoatL10n.sourceText("\(count) working threads", locale: locale)
        case .snoozed:
            count == 1 ? GoatL10n.sourceText("\(count) snoozed thread", locale: locale) : GoatL10n.sourceText("\(count) snoozed threads", locale: locale)
        case .settled:
            count == 1 && !isAtLeast ? GoatL10n.sourceTextInContext("thread-list", "\(count) thread", locale: locale)
                : GoatL10n.sourceTextInContext("thread-list", "\("\(count)\(isAtLeast ? "+" : "")") threads", locale: locale)
        }
    }

    func toggleHint(expanded: Bool, locale: Locale) -> String {
        switch self {
        case .working:
            expanded ? GoatL10n.sourceText("Collapses the working threads.", locale: locale) : GoatL10n.sourceText("Expands the working threads.", locale: locale)
        case .snoozed:
            expanded ? GoatL10n.sourceText("Collapses the snoozed threads.", locale: locale) : GoatL10n.sourceText("Expands the snoozed threads.", locale: locale)
        case .settled:
            expanded ? GoatL10n.sourceText("Collapses the threads.", locale: locale) : GoatL10n.sourceText("Expands the threads.", locale: locale)
        }
    }
}
