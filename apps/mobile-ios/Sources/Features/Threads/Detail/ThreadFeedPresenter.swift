import Foundation

/// One activity as a work-log row (RN `ThreadFeedActivity` with `live`, `groupStandIn`, `groupedToolDetail`).
public struct ThreadWorkActivityRow: Identifiable, Sendable, Equatable {
    public let activity: ThreadFeedActivity
    /// The row is the turn's live tail and shimmers.
    public let isLive: Bool
    /// A lone call stands in for its group: it carries the group's id and label (`lib/threadActivity.ts:1688-1699`).
    public let standInGroupID: String?
    public let standInLabel: String?
    /// Enclosing turn's checkpoint summary when present, allowing `.fileChange` rows without an inline patch
    /// to expand into checkpoint diff / full diff review (RN `FileChangeInlineDiff`).
    public let turnCheckpoint: ThreadFeedCheckpoint?

    public init(
        activity: ThreadFeedActivity,
        isLive: Bool,
        standInGroupID: String?,
        standInLabel: String?,
        turnCheckpoint: ThreadFeedCheckpoint? = nil
    ) {
        self.activity = activity
        self.isLive = isLive
        self.standInGroupID = standInGroupID
        self.standInLabel = standInLabel
        self.turnCheckpoint = turnCheckpoint
    }

    public var id: String { activity.id }

    /// True when tapping this row expands details (including `.fileChange` rows backed by a turn checkpoint).
    public var canExpand: Bool {
        if activity.canExpand { return true }
        return activity.kind == .fileChange && activity.lifecycle != .failed && turnCheckpoint != nil
    }
}

public struct ThreadWorkLogRowsModel: Identifiable, Sendable, Equatable {
    public let id: String
    public let rows: [ThreadWorkActivityRow]
    /// Rows listed under an opened group header (scroll inside a 256pt box).
    public let isGroupDetail: Bool
    public var continuesWorkLog: Bool
}

public struct ThreadWorkToggleModel: Identifiable, Sendable, Equatable {
    public let id: String
    public let groupID: String
    public let runID: String?
    public let itemCount: Int
    public let isExpanded: Bool
    public let summary: String
    public let summaryKind: ThreadWorkGroupSummaryKind
    public let hasFailure: Bool
    public let lineCounts: ThreadFeedLineCounts?
    public let isLive: Bool
    public let shimmers: Bool
    public let thought: String?
    public var checkpoint: ThreadFeedCheckpoint?
    public var continuesWorkLog: Bool
    /// The reasoning item `thought` comes from while the agent still writes it. The row follows its text.
    var liveThoughtItemID: String? = nil
}

public struct ThreadRunFoldModel: Identifiable, Sendable, Equatable {
    public let id: String
    public let runID: String
    public let label: String
    public let isExpanded: Bool
    /// The live "Working for …" row of the running turn, which does not respond to taps.
    public let isWorking: Bool
    /// When the running turn started; nil when the source carries no real times ("Working").
    public let workingSince: Date?
    public let loadsDeferredWork: Bool
    public var checkpoint: ThreadFeedCheckpoint?
}

public struct ThreadSubagentGroupModel: Identifiable, Sendable, Equatable {
    public let id: String
    public let subagents: [ThreadFeedSubagent]
}

public struct ThreadFeedMessageRow: Identifiable, Sendable, Equatable {
    public let message: ThreadFeedMessage
    /// Copy, fork, read-aloud and time sit only under a settled turn's last reply (`renderMessageEntry.tsx:85-93`).
    public let showsAssistantMeta: Bool
    public var checkpoint: ThreadFeedCheckpoint?
    /// The turn's saved artifacts, set on the row that shows the turn's meta (RN `TurnArtifactCards` by run).
    public var artifacts: [ThreadFeedArtifactRef] = []
    /// Child/launched thread cards started or messaged in this turn (Desktop/RN `TurnThreadCards`).
    public var turnThreadCards: [ThreadFeedTurnThreadCard] = []
    /// RN `canReadResponse` (`thread-feed/assistantReader.ts:6-19`): a settled assistant reply of at least 800
    /// UTF-16 units in a run that did not fail.
    public var canReadResponse: Bool = false

    /// A message sent from this screen keeps the row it got then, whatever ID the host gives it.
    public var id: String { message.item.sentRowID ?? message.id }
}

public enum ThreadFeedRow: Identifiable, Sendable, Equatable {
    case message(ThreadFeedMessageRow)
    case runFold(ThreadRunFoldModel)
    case workToggle(ThreadWorkToggleModel)
    case workLog(ThreadWorkLogRowsModel)
    case subagents(ThreadSubagentGroupModel)
    case thinking(id: String, label: String)
    /// An HTML render, a sent message or an MCP app (RN `renderFeedEntry.tsx:115-224`).
    case item(ThreadFeedRetainedItem)

    public var id: String {
        switch self {
        case .message(let row): return row.id
        case .runFold(let row): return row.id
        case .workToggle(let row): return row.id
        case .workLog(let row): return row.id
        case .subagents(let row): return row.id
        case .thinking(let id, _): return id
        case .item(let item): return item.id
        }
    }

    /// The group of tool calls this row stands for.
    var workGroupID: String? {
        switch self {
        case .workToggle(let model): model.groupID
        case .workLog(let model): model.isGroupDetail ? nil : model.rows.first?.standInGroupID
        default: nil
        }
    }

    /// The turn's live tail. The "Thinking" row shows only without one.
    var isLiveActivity: Bool {
        switch self {
        case .thinking: true
        case .workToggle(let model): model.shimmers
        case .workLog(let model): !model.isGroupDetail && model.rows.contains(where: \.isLive)
        default: false
        }
    }

    /// RN `isWorkLogFeedRow` (`lib/threadActivity.ts:1491-1506`).
    var isWorkLogRow: Bool {
        switch self {
        case .workToggle, .thinking: return true
        case .workLog(let model):
            return model.rows.allSatisfy { row in
                !row.activity.isProminent && row.activity.kind != .notification && row.activity.kind != .subagent
                    && row.activity.kind != .compaction && row.activity.kind != .handoff
            }
        default: return false
        }
    }
}

/// Which folds, groups and rows the reader opened (RN `ThreadFeedInteractionState`).
public struct ThreadFeedDisclosure: Sendable, Equatable {
    /// Off in the Zen tool-call mode, where RN folds nothing (`lib/threadActivity.ts:1227-1229`, `threadLiveFold.ts:27`). The
    /// marker for omitted history keeps its fold, because opening it is the only way to load that history.
    var foldsRuns = true
    /// The groups shown so far. A group is named after its first call, and keeps that name when an older page adds calls before it.
    var knownWorkGroupIDs: Set<String> = []
    public var expandedRunIDs: Set<String> = []
    public var expandedWorkGroupIDs: Set<String> = []
    public var expandedWorkRowIDs: Set<String> = []

    public init(
        expandedRunIDs: Set<String> = [],
        expandedWorkGroupIDs: Set<String> = [],
        expandedWorkRowIDs: Set<String> = []
    ) {
        self.expandedRunIDs = expandedRunIDs
        self.expandedWorkGroupIDs = expandedWorkGroupIDs
        self.expandedWorkRowIDs = expandedWorkRowIDs
    }
}

/// Pure port of RN `deriveThreadFeedPresentation` (`apps/mobile/src/lib/threadActivity.ts:1121-1773`).
public enum ThreadFeedPresenter {
    public static let liveActivityRowID = "live-activity-row"

    /// The last row already says the context is being compacted.
    private static func isCompacting(_ entry: ThreadFeedGroupedEntry?) -> Bool {
        entry?.group?.activities.contains { $0.kind == .compaction && $0.lifecycle == .inProgress } ?? false
    }

    /// The rows for the host's feed; queued outbox messages are set aside by `rows(for:disclosure:timingKnown:)`.
    static func presentedRows(
        for source: ThreadFeedSource,
        disclosure: ThreadFeedDisclosure,
        timingKnown: Bool = true
    ) -> [ThreadFeedRow] {
        let latestRun = source.latestRun
        let isWorking = source.activeWorkStartedAt != nil && latestRun?.status != .preparing
        let activeRunID = (latestRun?.isUnsettled == true) ? latestRun?.runID : nil

        let grouped = ThreadFeedGrouping.groupAdjacentActivities(source.entries)
        let sourceFeed = grouped.enumerated().map { index, entry in
            settleSupersededReasoning(entry, isTail: index == grouped.count - 1)
        }
        let failedRunIDs = ThreadFeedRunFolds.failedRunIDs(sourceFeed, latestRun: latestRun)
        let activeTailID = sourceFeed.last?.group?.id
        let foldsRuns = disclosure.foldsRuns
        let folds = ThreadFeedRunFolds.derive(
            foldsRuns ? sourceFeed : sourceFeed.filter { $0.group?.activities.contains(where: \.deferredWork) == true },
            latestRun: latestRun,
            runlessWorkActive: isWorking && source.runlessWorkActive,
            failedRunIDs: foldsRuns ? failedRunIDs : [],
            timingKnown: foldsRuns && timingKnown
        )
        var collapsed = Set<String>()
        for fold in folds.values where !disclosure.expandedRunIDs.contains(fold.runID) {
            collapsed.formUnion(fold.hiddenEntryIDs)
        }
        let terminalIDs = ThreadFeedRunFolds.terminalAssistantMessageIDs(sourceFeed)
        let artifactsByMessage = ThreadFeedRunFolds.turnArtifactsByTerminalMessage(sourceFeed)
        var checkpointByRun: [String: ThreadFeedCheckpoint] = [:]
        for entry in source.entries {
            if case .message(let message) = entry, let checkpoint = message.checkpoint {
                checkpointByRun[checkpoint.runID] = checkpoint
            }
        }
        let turnCards = TurnThreadCardsExtractor.cardsByTerminalMessage(sourceFeed, activeRunID: activeRunID)
        let turnThreadCardsByMessage = turnCards.byMessage
        let coveredThreadCardRunIDs = turnCards.coveredRunIDs
        var liveFold = LiveFold(
            feed: sourceFeed,
            activeRunID: activeRunID,
            startedAt: source.activeWorkStartedAt,
            working: isWorking && foldsRuns,
            runless: source.runlessWorkActive,
            timingKnown: timingKnown
        )

        var result: [ThreadFeedRow] = []
        for entry in sourceFeed {
            if let live = liveFold.before(entry) { result.append(live) }
            let isActiveTailGroup = isWorking && (activeRunID != nil || source.runlessWorkActive)
                && entry.group != nil && entry.id == activeTailID && entry.runID == activeRunID
            if let fold = folds[entry.id] {
                result.append(.runFold(ThreadRunFoldModel(
                    id: "run-fold:\(fold.runID)",
                    runID: fold.runID,
                    label: fold.label,
                    isExpanded: disclosure.expandedRunIDs.contains(fold.runID),
                    isWorking: false,
                    workingSince: nil,
                    loadsDeferredWork: fold.deferredWork
                )))
            }
            guard !collapsed.contains(entry.id) else { continue }
            switch entry {
            case .message(let message):
                let unsettled = message.item.role != .user && activeRunID != nil && message.runID == activeRunID
                let showsMeta = message.item.role != .user && terminalIDs.contains(message.id)
                    && !unsettled && !message.item.isStreaming
                var messageRow = ThreadFeedMessageRow(
                    message: message,
                    showsAssistantMeta: showsMeta,
                    checkpoint: message.checkpoint,
                    artifacts: showsMeta ? (artifactsByMessage[message.id] ?? []) : [],
                    turnThreadCards: showsMeta ? (turnThreadCardsByMessage[message.id] ?? []) : []
                )
                if message.item.role == .assistant, !message.item.isStreaming, let runID = message.runID,
                   !failedRunIDs.contains(runID), message.item.body.utf16.count >= 800 {
                    messageRow.canReadResponse = true
                }
                result.append(.message(messageRow))
            case .group(let group):
                if let runID = group.runID, failedRunIDs.contains(runID) {
                    // A failed run's groups split into one row per item (`:1319-1341`).
                    for activity in group.activities {
                        result.append(.workLog(ThreadWorkLogRowsModel(
                            id: "work-row:\(activity.id)",
                            rows: [ThreadWorkActivityRow(
                                activity: activity,
                                isLive: false,
                                standInGroupID: nil,
                                standInLabel: nil,
                                turnCheckpoint: activity.runID.flatMap { checkpointByRun[$0] }
                            )],
                            isGroupDetail: false,
                            continuesWorkLog: false
                        )))
                    }
                    continue
                }
                appendPresentedGroup(
                    &result,
                    group,
                    disclosure: disclosure,
                    activeRunID: activeRunID,
                    isWorking: isWorking,
                    activeTail: isActiveTailGroup,
                    checkpointByRun: checkpointByRun,
                    coveredThreadCardRunIDs: coveredThreadCardRunIDs
                )
            case .item(let item):
                result.append(.item(item))
            }
        }
        if let trailing = liveFold.end() { result.append(trailing) }

        let replyIsStreaming: Bool = {
            if case .message(let row) = result.last { return row.message.item.role != .user && row.message.item.isStreaming }
            return false
        }()
        let hasActiveOpenRun = activeRunID != nil || (source.runlessWorkActive && latestRun == nil)
        if hasActiveOpenRun, isWorking, source.activeWorkStartedAt != nil, latestRun?.turnEnded != true, !replyIsStreaming,
           !Self.isCompacting(sourceFeed.last),
           !result.contains(where: \.isLiveActivity) {
            let waitingOn = activeRunID.map { runningSubagentsAtRunTail(sourceFeed, runID: $0) } ?? 0
            let label = waitingOn == 0
                ? "Thinking"
                : (waitingOn == 1 ? "Waiting on a subagent" : "Waiting on \(waitingOn) subagents")
            result.append(.thinking(id: liveActivityRowID, label: label))
        }

        placeCheckpoints(&result)
        // Adjacent work-log rows sit flush (`:1419-1429`).
        for index in result.indices where index + 1 < result.count {
            guard result[index].isWorkLogRow, result[index + 1].isWorkLogRow else { continue }
            switch result[index] {
            case .workToggle(var model):
                model.continuesWorkLog = true
                result[index] = .workToggle(model)
            case .workLog(var model):
                model.continuesWorkLog = true
                result[index] = .workLog(model)
            default:
                break
            }
        }
        return result
    }

    // MARK: - Groups

    private static func appendPresentedGroup(
        _ result: inout [ThreadFeedRow],
        _ group: ThreadFeedActivityGroup,
        disclosure: ThreadFeedDisclosure,
        activeRunID: String?,
        isWorking: Bool,
        activeTail: Bool,
        checkpointByRun: [String: ThreadFeedCheckpoint],
        coveredThreadCardRunIDs: Set<String> = []
    ) {
        if group.isSubagentGroup {
            result.append(.subagents(ThreadSubagentGroupModel(
                id: "subagents:\(group.id)",
                subagents: group.activities.compactMap(\.subagent)
            )))
            return
        }
        if group.isCompaction || group.isHandoff || group.activities.contains(where: { $0.kind == .userInputRequest && $0.questionAnswer != nil }) {
            result.append(.workLog(ThreadWorkLogRowsModel(
                id: "work-row:\(group.id)",
                rows: group.activities.map {
                    ThreadWorkActivityRow(
                        activity: $0,
                        isLive: false,
                        standInGroupID: nil,
                        standInLabel: nil,
                        turnCheckpoint: $0.runID.flatMap { checkpointByRun[$0] }
                    )
                },
                isGroupDetail: false,
                continuesWorkLog: false
            )))
            return
        }
        // Group anchors: a prominent item or a failed provider error starts a new anchor (`:1561-1571`).
        var anchorByActivity: [String: String] = [:]
        var anchor: String?
        for activity in group.activities {
            if activity.isProminent {
                anchor = nil
                continue
            }
            if anchor == nil { anchor = activity.id }
            anchorByActivity[activity.id] = anchor
        }
        let visible = group.activities.filter { activity in
            // Desktop parity (`apps/web/src/components/chat/turnThreadTargets.ts:141-151`): once a run's
            // closing assistant reply renders `TurnThreadCards`, suppress duplicate standalone `thread_created` rows.
            if activity.kind == .threadCreated,
               let runID = activity.runID ?? group.runID,
               coveredThreadCardRunIDs.contains(runID) {
                return false
            }
            return isVisible(activity) || (isWorking && activity.lifecycle == .inProgress && activity.runID == activeRunID)
        }
        guard !visible.isEmpty else { return }
        var run: [ThreadFeedActivity] = []
        var named: Set<String> = []
        func flush(trailing: Bool) {
            guard let first = run.first else { return }
            let known = run.lazy.map { "work-group:\($0.id)" }.filter(disclosure.knownWorkGroupIDs.contains)
            var groupID = known.first(where: disclosure.expandedWorkGroupIDs.contains) ?? known.first
                ?? "work-group:\(anchorByActivity[first.id] ?? first.id)"
            // A notice inside a group splits it. Each part is a group with a row of its own, named after its own first call.
            if !named.insert(groupID).inserted {
                groupID = "work-group:\(first.id)"
                named.insert(groupID)
            }
            appendToolGroupRows(
                &result,
                sourceGroup: group,
                activities: run,
                groupID: groupID,
                disclosure: disclosure,
                activeRunID: activeRunID,
                isWorking: isWorking,
                activeTail: activeTail && trailing,
                checkpointByRun: checkpointByRun
            )
            run = []
        }
        for activity in visible {
            if !activity.isProminent && activity.kind != .notification {
                run.append(activity)
                continue
            }
            flush(trailing: false)
            result.append(.workLog(ThreadWorkLogRowsModel(
                id: "work-row:\(activity.id)",
                rows: [ThreadWorkActivityRow(
                    activity: activity,
                    isLive: false,
                    standInGroupID: nil,
                    standInLabel: nil,
                    turnCheckpoint: activity.runID.flatMap { checkpointByRun[$0] }
                )],
                isGroupDetail: false,
                continuesWorkLog: false
            )))
        }
        flush(trailing: true)
    }

    /// RN `appendToolGroupRows` (`lib/threadActivity.ts:1632-1773`).
    private static func appendToolGroupRows(
        _ result: inout [ThreadFeedRow],
        sourceGroup: ThreadFeedActivityGroup,
        activities: [ThreadFeedActivity],
        groupID: String,
        disclosure: ThreadFeedDisclosure,
        activeRunID: String?,
        isWorking: Bool,
        activeTail: Bool,
        checkpointByRun: [String: ThreadFeedCheckpoint]
    ) {
        guard let lastActivity = activities.last else { return }
        let expanded = disclosure.expandedWorkGroupIDs.contains(groupID)
        let latestActive = activities.last { isWorking && $0.lifecycle == .inProgress && $0.runID == activeRunID }
        let live = activeTail || latestActive != nil
        let latest = latestActive ?? lastActivity
        let shimmer = activeTail && (latestActive != nil || latest.outcome == .success)
        let single: ThreadFeedActivity? = activities.count == 1 ? latest : nil
        let liveThinking = live && !expanded
            && activities.contains { $0.kind == .reasoning && $0.isStreaming }
        let thoughtActivity = (live && !expanded)
            ? activities.last { $0.kind == .reasoning && !($0.detail ?? "").trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
            : nil
        let thought = thoughtActivity?.detail.map(ThreadWorkLogText.liveThought) ?? ""

        let summary: String
        if live {
            if (expanded || !thought.isEmpty || liveThinking), latest.kind == .reasoning {
                summary = ThreadWorkLogL10n.thought(inProgress: latest.lifecycle == .inProgress)
            } else {
                summary = liveSummary(latest, presentTense: live)
            }
        } else if let single, single.kind.isToolLike, single.action != .edit {
            summary = singleCallLabel(single, expanded: expanded)
        } else if let single, !single.kind.isToolLike {
            summary = single.displayLabel
        } else {
            summary = ThreadWorkGroupSummarizer.summary(for: activities).summary
        }
        // The same row from the first call of a group to its summary, whatever it shows meanwhile.
        let rowID = "row:\(groupID)"

        if let single, single.kind != .reasoning {
            result.append(.workLog(ThreadWorkLogRowsModel(
                id: rowID,
                rows: [ThreadWorkActivityRow(
                    activity: single,
                    isLive: shimmer,
                    standInGroupID: groupID,
                    standInLabel: summary,
                    turnCheckpoint: single.runID.flatMap { checkpointByRun[$0] }
                )],
                isGroupDetail: false,
                continuesWorkLog: true
            )))
            return
        }
        let kind = ThreadWorkGroupSummarizer.kind(for: live ? [latest] : activities)
        let lineCounts: ThreadFeedLineCounts? = (!live && kind == .action(.edit))
            ? ThreadWorkGroupSummarizer.lineCounts(for: activities)
            : nil
        result.append(.workToggle(ThreadWorkToggleModel(
            id: rowID,
            groupID: groupID,
            runID: sourceGroup.runID,
            itemCount: activities.count,
            isExpanded: expanded,
            summary: summary,
            summaryKind: kind,
            hasFailure: activities.last(where: { $0.kind.isToolLike })?.indicatesFailure == true,
            lineCounts: lineCounts,
            isLive: live,
            shimmers: shimmer,
            thought: thought.isEmpty ? nil : thought,
            checkpoint: nil,
            continuesWorkLog: false,
            liveThoughtItemID: thoughtActivity?.liveReasoningItemID
        )))
        guard expanded else { return }
        result.append(.workLog(ThreadWorkLogRowsModel(
            id: "work-details:\(groupID)",
            rows: activities.map { activity in
                ThreadWorkActivityRow(
                    activity: activity,
                    isLive: isWorking && activity.id == latest.id && activity.lifecycle == .inProgress
                        && activity.runID == activeRunID,
                    standInGroupID: nil,
                    standInLabel: nil,
                    turnCheckpoint: activity.runID.flatMap { checkpointByRun[$0] }
                )
            },
            isGroupDetail: true,
            continuesWorkLog: false
        )))
    }

    // MARK: - Labels and visibility

    /// RN `threadFeedActivityIsVisible` (`lib/threadActivity.ts:651-662`).
    static func isVisible(_ activity: ThreadFeedActivity) -> Bool {
        activity.isProminent || activity.lifecycle == .stopped || activity.lifecycle == .declined
            || activity.lifecycle == .idle || !(activity.kind.isToolLike && activity.outcome == .neutral)
    }

    /// RN `liveToolActivitySummary` (`lib/threadLiveToolSummary.ts:10-37`).
    static func liveSummary(_ activity: ThreadFeedActivity, presentTense: Bool) -> String {
        let inProgress = presentTense || activity.lifecycle == .inProgress
        if activity.kind == .reasoning {
            let detail = activity.detail?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            return ThreadWorkLogText.compact(detail.isEmpty ? ThreadWorkLogL10n.thought(inProgress: inProgress) : detail)
        }
        if activity.lifecycle == .inProgress, let liveLabel = activity.liveLabel { return liveLabel }
        return activity.displayLabel
    }

    /// RN `singleToolCallLabel` (`lib/threadActivity.ts:609-620`).
    static func singleCallLabel(_ activity: ThreadFeedActivity, expanded: Bool) -> String {
        if activity.kind == .reasoning {
            if expanded { return ThreadWorkLogL10n.thought() }
            let compact = ThreadWorkLogText.compact(activity.detail ?? "")
            return compact.isEmpty ? ThreadWorkLogL10n.thought() : compact
        }
        return activity.displayLabel
    }

    /// RN `settleSupersededReasoning` (`lib/threadActivity.ts:1028-1056`).
    static func settleSupersededReasoning(_ entry: ThreadFeedGroupedEntry, isTail: Bool) -> ThreadFeedGroupedEntry {
        guard case .group(var group) = entry else { return entry }
        var changed = false
        for index in group.activities.indices {
            let activity = group.activities[index]
            guard activity.kind == .reasoning, activity.lifecycle == .inProgress,
                  !isTail || index < group.activities.count - 1 else { continue }
            group.activities[index] = activity.settled()
            changed = true
        }
        return changed ? .group(group) : entry
    }

    /// RN `runningSubagentsAtRunTail` (`lib/threadActivity.ts:1469-1489`).
    static func runningSubagentsAtRunTail(_ feed: [ThreadFeedGroupedEntry], runID: String) -> Int {
        var running = 0
        for entry in feed.reversed() {
            if let message = entry.assistantMessage, !message.item.isStreaming, message.runID == runID { continue }
            guard let group = entry.group, group.runID == runID else { break }
            if group.activities.contains(where: { $0.kind != .subagent }) { break }
            running += group.activities.filter { $0.subagent?.status.isActive == true }.count
        }
        return running
    }

    /// RN puts a turn's diff stat on its fold row, else its first work header, else its reply (`:1386-1418`).
    private static func placeCheckpoints(_ result: inout [ThreadFeedRow]) {
        var checkpointByRun: [String: ThreadFeedCheckpoint] = [:]
        for row in result {
            if case .message(let message) = row, let checkpoint = message.checkpoint {
                checkpointByRun[checkpoint.runID] = checkpoint
            }
        }
        guard !checkpointByRun.isEmpty else { return }
        var placedRuns = Set<String>()
        for index in result.indices {
            switch result[index] {
            case .runFold(var fold):
                let base = fold.runID.components(separatedBy: ":steer:").first ?? fold.runID
                guard fold.runID == base, let checkpoint = checkpointByRun[base], !placedRuns.contains(base) else { continue }
                fold.checkpoint = checkpoint
                result[index] = .runFold(fold)
                placedRuns.insert(base)
            default:
                continue
            }
        }
        for index in result.indices {
            guard case .workToggle(var toggle) = result[index] else { continue }
            guard let runID = toggle.runID, let checkpoint = checkpointByRun[runID],
                  !placedRuns.contains(runID) else { continue }
            toggle.checkpoint = checkpoint
            result[index] = .workToggle(toggle)
            placedRuns.insert(runID)
        }
        for index in result.indices {
            guard case .message(var message) = result[index], let checkpoint = message.checkpoint,
                  placedRuns.contains(checkpoint.runID) else { continue }
            message.checkpoint = nil
            result[index] = .message(message)
        }
    }
}

/// RN `createLiveFold` (`apps/mobile/src/lib/threadLiveFold.ts:8-74`).
struct LiveFold {
    private let row: ThreadFeedRow?
    private let activeRunID: String?
    private let prompt: ThreadFeedMessage?
    private var placed = false
    private var ready: Bool

    init(
        feed: [ThreadFeedGroupedEntry],
        activeRunID: String?,
        startedAt: Date?,
        working: Bool,
        runless: Bool,
        timingKnown: Bool
    ) {
        let prompt = (activeRunID == nil && runless)
            ? feed.last(where: { $0.userMessage != nil && $0.runID == nil })?.userMessage
            : nil
        let runID = activeRunID ?? prompt.map { "runless:\($0.id)" }
        if working, let startedAt, let runID {
            row = .runFold(ThreadRunFoldModel(
                id: "run-fold:\(runID)",
                runID: runID,
                label: "Working",
                isExpanded: false,
                isWorking: true,
                workingSince: timingKnown ? startedAt : nil,
                loadsDeferredWork: false
            ))
        } else {
            row = nil
        }
        self.activeRunID = activeRunID
        self.prompt = prompt
        ready = row != nil && activeRunID != nil
            && !feed.contains(where: { $0.userMessage != nil && $0.runID == activeRunID })
    }

    mutating func before(_ entry: ThreadFeedGroupedEntry) -> ThreadFeedRow? {
        guard let row, !placed, entry.runID == activeRunID else { return nil }
        if let user = entry.userMessage {
            ready = activeRunID != nil || user.id == prompt?.id
            return nil
        }
        let outside: Bool
        switch entry {
        case .item:
            // RN `createLiveFold` (`threadLiveFold.ts:52-55`): retained items stay outside the live Working fold.
            outside = true
        case .group(let group):
            outside = group.activities.contains { activity in
                activity.isProminent || activity.questionAnswer != nil || activity.kind == .notification
                    || activity.kind == .handoff || activity.subagent?.status.isActive == true
                    || activity.kind == .compaction
            }
        case .message:
            outside = false
        }
        guard ready, !outside else { return nil }
        placed = true
        return row
    }

    func end() -> ThreadFeedRow? {
        placed ? nil : row
    }
}

extension ThreadFeedActivity {
    /// The same item marked completed (RN settles a superseded thought).
    func settled() -> ThreadFeedActivity {
        ThreadFeedActivity(
            id: id, createdAt: createdAt, runID: runID, attemptID: attemptID, kind: kind, lifecycle: .completed,
            action: action, label: label, liveLabel: liveLabel, callText: callText, detail: detail,
            exitCode: exitCode, changedFiles: changedFiles, searchQuery: searchQuery, searchGlob: searchGlob,
            searchTarget: searchTarget, lineCounts: lineCounts, inlineDiff: inlineDiff, patchOmitted: patchOmitted,
            indicatesFailure: indicatesFailure, isProminentItem: isProminentItem, isUsageLimit: isUsageLimit,
            questionAnswer: questionAnswer, subagent: subagent, isStreaming: false, deferredWork: deferredWork,
            delegatedChildID: delegatedChildID, notifiedChildThreadID: notifiedChildThreadID,
            savedArtifact: savedArtifact, turnThreadCards: turnThreadCards
        )
    }
}

