import Foundation
import Observation

/// Builds the feed source a thread renders: the core's turn items when it sends them, otherwise the
/// message list the snapshot carries today, read as runless turns (RN `runless:<prompt id>` keys).
public enum ThreadFeedSourceResolver {
    public struct Resolved: Sendable, Equatable {
        public let source: ThreadFeedSource
        /// False when entries carry no real times; folds then read "Worked" and "Working" without a duration.
        public let timingKnown: Bool
    }

    public static func resolve(
        feed: ThreadFeedSource?,
        messages: [ThreadMessageItem],
        isStreamingActive: Bool
    ) -> Resolved {
        if let feed { return Resolved(source: merge(feed, messages: messages), timingKnown: true) }
        // Messages that all carry the host's times fold with a real duration; otherwise the fold reads "Worked".
        let timed = !messages.isEmpty && messages.allSatisfy { $0.createdAt != nil || $0.updatedAt != nil }
        return Resolved(source: legacySource(messages, isStreamingActive: isStreamingActive), timingKnown: timed)
    }

    /// The feed's messages take the view model's latest copy (streaming flags, committed text), keeping the feed message's
    /// times where that copy has none (the footer formats them, RN `renderMessageEntry.tsx:80`, P10CD-05) and its run, phase,
    /// checkpoint, artifacts and attachments; messages the feed does not have yet (optimistic sends) follow it.
    static func merge(_ feed: ThreadFeedSource, messages: [ThreadMessageItem]) -> ThreadFeedSource {
        let latestByID = Dictionary(messages.map { ($0.id, $0) }, uniquingKeysWith: { _, last in last })
        var seen = Set<String>()
        var entries: [ThreadFeedSourceEntry] = feed.entries.map { entry in
            guard case .message(let message) = entry else { return entry }
            seen.insert(message.id)
            let item = (latestByID[message.id] ?? message.item)
                .withFeedDates(createdAt: message.createdAt, updatedAt: message.updatedAt)
            guard item != message.item else { return entry }
            return .message(ThreadFeedMessage(
                item: item,
                runID: message.runID,
                intent: message.intent,
                phase: message.phase,
                createdAt: message.createdAt,
                updatedAt: message.updatedAt,
                checkpoint: message.checkpoint,
                artifacts: message.artifacts,
                attachmentCount: message.attachmentCount
            ))
        }
        let tailDate = feed.entries.last.map(entryDate) ?? Date(timeIntervalSinceReferenceDate: 0)
        for message in messages where !seen.contains(message.id) {
            let isLiveOrQueuedTail: Bool = {
                if message.id == "streaming-tail" || message.isStreaming { return true }
                if case .queued = message.localTime { return true }
                if case .sending = message.localTime { return true }
                // Dated by this phone, whose clock may differ from the host's. The host's copy brings the real place.
                if case .now = message.localTime, message.role == .user { return true }
                return false
            }()
            if !isLiveOrQueuedTail,
               let msgDate = message.createdAt ?? message.updatedAt,
               let insertIndex = entries.firstIndex(where: { entryStart($0) > msgDate })
            {
                entries.insert(
                    .message(ThreadFeedMessage(item: message, runID: nil, createdAt: msgDate, updatedAt: message.updatedAt ?? msgDate)),
                    at: insertIndex
                )
            } else {
                let effectiveDate = message.createdAt ?? message.updatedAt ?? tailDate
                entries.append(.message(ThreadFeedMessage(
                    item: message, runID: nil, createdAt: effectiveDate, updatedAt: message.updatedAt ?? effectiveDate
                )))
            }
        }
        return ThreadFeedSource(
            entries: entries,
            latestRun: feed.latestRun,
            activeWorkStartedAt: feed.activeWorkStartedAt,
            runlessWorkActive: feed.runlessWorkActive
        )
    }

    /// A snapshot with messages only (what the live client sends today). Tool calls and the diff preview inside a message,
    /// and every `.tool` message, become work items, as RN turns non-message items into activities
    /// (`lib/threadActivity.ts:1881-1995`). Entries take the host's times when they have them.
    static func legacySource(_ messages: [ThreadMessageItem], isStreamingActive: Bool) -> ThreadFeedSource {
        var entries: [ThreadFeedSourceEntry] = []
        var tick = 0.0
        func nextDate() -> Date {
            tick += 1
            return Date(timeIntervalSinceReferenceDate: tick)
        }
        var lastPromptDate: Date?
        for message in messages {
            let stamp = message.createdAt ?? message.updatedAt
            if message.role != .user {
                for call in message.toolCalls {
                    entries.append(.activity(activity(for: call, messageID: message.id, at: stamp ?? nextDate())))
                }
                if let diff = message.diffPreview {
                    entries.append(.activity(activity(for: diff, at: stamp ?? nextDate())))
                }
            }
            if message.role == .tool {
                if message.toolCalls.isEmpty, message.diffPreview == nil {
                    entries.append(.activity(activity(forToolMessage: message, at: stamp ?? nextDate())))
                }
                continue
            }
            let date = stamp ?? nextDate()
            if message.role == .user { lastPromptDate = date }
            entries.append(.message(ThreadFeedMessage(item: message, runID: nil, createdAt: date, updatedAt: message.updatedAt ?? date)))
        }
        return ThreadFeedSource(
            entries: entries,
            latestRun: nil,
            activeWorkStartedAt: isStreamingActive ? lastPromptDate : nil,
            runlessWorkActive: isStreamingActive
        )
    }

    /// A tool entry the client sent as a message: its text is the call (the command or tool line).
    static func activity(forToolMessage message: ThreadMessageItem, at date: Date) -> ThreadFeedActivity {
        let text = message.body.trimmingCharacters(in: .whitespacesAndNewlines)
        return ThreadFeedActivity(
            id: "\(message.id):tool",
            createdAt: date,
            runID: nil,
            kind: .dynamicTool,
            lifecycle: message.isStreaming ? .inProgress : .completed,
            action: .other,
            label: ThreadWorkLogText.compact(text.split(separator: "\n").first.map(String.init) ?? ""),
            callText: text.isEmpty ? nil : text
        )
    }

    static func activity(for call: ThreadToolCallCard, messageID: String, at date: Date) -> ThreadFeedActivity {
        let lifecycle: ThreadFeedLifecycle
        switch call.status {
        case .running: lifecycle = .inProgress
        case .succeeded: lifecycle = .completed
        case .failed: lifecycle = .failed
        }
        return ThreadFeedActivity(
            id: "\(messageID):tool:\(call.id)",
            createdAt: date,
            runID: nil,
            kind: .dynamicTool,
            lifecycle: lifecycle,
            action: .other,
            label: ThreadWorkLogText.compact(call.toolName),
            callText: call.argumentsPreview.isEmpty ? nil : call.argumentsPreview,
            detail: call.outputPreview.isEmpty ? nil : call.outputPreview,
            indicatesFailure: call.status == .failed,
            // RN reads the saved artifact from the completed call's input and output (turnArtifactCards.logic.ts:34-55).
            savedArtifact: call.status == .succeeded
                ? ThreadTurnArtifactProjection.savedArtifact(
                    toolName: call.toolName, inputJSON: call.argumentsPreview, outputJSON: call.outputPreview,
                    sourceItemID: "\(messageID):tool:\(call.id)"
                )
                : nil
        )
    }

    static func activity(for diff: ThreadDiffPreview, at date: Date) -> ThreadFeedActivity {
        ThreadFeedActivity(
            id: "diff:\(diff.id)",
            createdAt: date,
            runID: nil,
            kind: .fileChange,
            lifecycle: .completed,
            action: .edit,
            label: ThreadWorkLogText.compact(diff.filePath),
            changedFiles: [diff.filePath],
            lineCounts: ThreadFeedLineCounts(additions: diff.additions, deletions: diff.deletions),
            inlineDiff: diff.unifiedDiff.isEmpty ? nil : diff.unifiedDiff
        )
    }

    /// When the entry began. A sent message goes below an answer that was already being written.
    private static func entryStart(_ entry: ThreadFeedSourceEntry) -> Date {
        if case .message(let message) = entry { return message.createdAt }
        return entryDate(entry)
    }

    private static func entryDate(_ entry: ThreadFeedSourceEntry) -> Date {
        switch entry {
        case .message(let message): return message.updatedAt
        case .activity(let activity): return activity.createdAt
        case .item(let item): return item.createdAt
        }
    }
}

/// Per-item lazy fetch & cache state for expanded `.fileChange` work-log rows (RN `FileChangeInlineDiff`).
public enum ThreadInlineFileDiffState: Sendable, Equatable {
    case loading
    case loaded(patch: String, displayPath: String?, lineCount: Int, exceedsInlineLimit: Bool)
    case empty(message: String, awaitingTurnSettlement: Bool = false)
    case failed(message: String)
}

/// What the reader opened in one thread screen (RN `ThreadFeedInteractionState`, `ThreadFeed.tsx:226-232`).
/// It lives as long as the thread screen; leaving the thread resets it.
@Observable
@MainActor
public final class ThreadFeedState {
    public private(set) var disclosure = ThreadFeedDisclosure()
    public private(set) var copiedRowID: String?
    /// Per-item lazily fetched file-change inline diffs cached in memory for instant re-toggle.
    public private(set) var inlineFileDiffStates: [String: ThreadInlineFileDiffState] = [:]
    /// Inner scroll offset of each opened group, so an opened group comes back where the reader left it.
    /// Excluded from `@Observable` tracking so 120Hz work-log scrolling never invalidates SwiftUI feed rows.
    @ObservationIgnored public var groupScrollOffsets: [String: CGFloat] = [:]
    /// What a person chose on each workflow card, by task id.
    var workflowChoices: [String: ThreadWorkflowCardChoice] = [:]

    @ObservationIgnored private var inFlightInlineDiffItemIDs: Set<String> = []

    @ObservationIgnored private var cachedResolveKey: (feed: ThreadFeedSource?, messages: [ThreadMessageItem], isStreamingActive: Bool, steerOrder: ThreadSteerOrderFacts)?
    @ObservationIgnored private var cachedResolved: ThreadFeedSourceResolver.Resolved?
    /// A reply opened from a search. Zen shows it even when it would hide it.
    public var revealedMessageID: String?
    @ObservationIgnored private var cachedInput: (ThreadFeedSourceResolver.Resolved, ThreadFeedDisclosure, SettingsToolCallVisibility, String?, language: String)?
    @ObservationIgnored private var cachedRows: [ThreadFeedRow] = []
    @ObservationIgnored private var shownWorkGroupIDs: Set<String> = []
    @ObservationIgnored private var copyResetTask: Task<Void, Never>?
    @ObservationIgnored private var lastLatestRun: ThreadFeedRun?
    @ObservationIgnored internal var perfResolveCount: Int = 0
    @ObservationIgnored internal var perfRowsComputeCount: Int = 0

    public init() {}

    /// Cached resolution of `ThreadDetailSnapshot` -> `ThreadFeedSourceResolver.Resolved` so unrelated
    /// `ThreadDetailView` re-evaluations (composer typing, scroll state, streaming tail deltas) never
    /// allocate message dictionaries or re-merge the feed.
    func resolved(for detail: ThreadDetailSnapshot, steerOrder: ThreadSteerOrderFacts = .empty) -> ThreadFeedSourceResolver.Resolved {
        if let cachedResolveKey,
           let cachedResolved,
           cachedResolveKey.isStreamingActive == detail.isStreamingActive,
           cachedResolveKey.steerOrder == steerOrder,
           cachedResolveKey.feed == detail.feed,
           cachedResolveKey.messages == detail.messages
        {
            return cachedResolved
        }
        perfResolveCount &+= 1
        let merged = ThreadFeedSourceResolver.resolve(
            feed: detail.feed,
            messages: detail.messages,
            isStreamingActive: detail.isStreamingActive
        )
        let next = ThreadFeedSourceResolver.Resolved(source: steerOrder.ordering(merged.source), timingKnown: merged.timingKnown)
        cachedResolveKey = (feed: detail.feed, messages: detail.messages, isStreamingActive: detail.isStreamingActive, steerOrder: steerOrder)
        cachedResolved = next
        return next
    }

    /// Rows for the feed, recomputed only when the source or the disclosure changes (never per streamed token:
    /// streaming text lives in `ThreadStreamingTailStore`). Guarantees unique `row.id`s so `LazyVStack`/`ForEach`
    /// never crashes on duplicate IDs across merged history pages.
    public func rows(for resolved: ThreadFeedSourceResolver.Resolved) -> [ThreadFeedRow] {
        let visibility = ThreadToolVisibilityPreference.current
        // The rows carry translated text.
        let language = GoatL10n.activeLocale.identifier
        if let cachedInput, cachedInput.language == language, cachedInput.2 == visibility, cachedInput.3 == revealedMessageID, cachedInput.0 == resolved, cachedInput.1 == disclosure { return cachedRows }
        perfRowsComputeCount &+= 1
        var disclosure = disclosure
        disclosure.knownWorkGroupIDs = shownWorkGroupIDs
        let rawRows = ThreadToolVisibilityPreference.rows(
            for: resolved, disclosure: disclosure, visibility: visibility, revealedMessageID: revealedMessageID
        )
        let rows = Self.deduplicatedRows(rawRows)
        cachedInput = (resolved, self.disclosure, visibility, revealedMessageID, language: language)
        cachedRows = rows
        shownWorkGroupIDs = Set(rows.compactMap(\.workGroupID))
        return rows
    }

    static func deduplicatedRows(_ rows: [ThreadFeedRow]) -> [ThreadFeedRow] {
        guard rows.count > 1 else { return rows }
        var seenIndexByID: [String: Int] = [:]
        seenIndexByID.reserveCapacity(rows.count)
        var result: [ThreadFeedRow] = []
        result.reserveCapacity(rows.count)
        for row in rows {
            if let idx = seenIndexByID[row.id] {
                result[idx] = row
            } else {
                seenIndexByID[row.id] = result.count
                result.append(row)
            }
        }
        return result
    }

    /// RN `onToggleTurnFold` (`useThreadFeedRowActions.ts:61-74`).
    public func toggleRunFold(_ runID: String) {
        if disclosure.expandedRunIDs.contains(runID) {
            disclosure.expandedRunIDs.remove(runID)
        } else {
            disclosure.expandedRunIDs.insert(runID)
        }
    }

    /// RN `onToggleWorkGroup` (`useThreadFeedRowActions.ts:31-42`).
    public func toggleWorkGroup(_ groupID: String) {
        if disclosure.expandedWorkGroupIDs.contains(groupID) {
            disclosure.expandedWorkGroupIDs.remove(groupID)
        } else {
            disclosure.expandedWorkGroupIDs.insert(groupID)
        }
    }

    /// RN `onToggleWorkRow` (`useThreadFeedRowActions.ts:44-59`): a lone row shares its group's state so its open
    /// details survive a second call joining.
    public func toggleWorkRow(_ rowID: String, standInGroupID: String?) {
        let expanded = !disclosure.expandedWorkRowIDs.contains(rowID)
        if expanded {
            disclosure.expandedWorkRowIDs.insert(rowID)
        } else {
            disclosure.expandedWorkRowIDs.remove(rowID)
        }
        if let standInGroupID {
            if expanded {
                disclosure.expandedWorkGroupIDs.insert(standInGroupID)
            } else {
                disclosure.expandedWorkGroupIDs.remove(standInGroupID)
            }
        }
    }

    public func isRowExpanded(_ rowID: String) -> Bool {
        disclosure.expandedWorkRowIDs.contains(rowID)
    }

    /// RN `onCopyWorkRow` (`useThreadFeedRowActions.ts:14-29`): "Copied" shows for 1.2 s.
    public func markCopied(_ rowID: String) {
        copiedRowID = rowID
        copyResetTask?.cancel()
        copyResetTask = Task { @MainActor [weak self] in
            try? await Task.sleep(for: .milliseconds(1_200))
            guard !Task.isCancelled, let self, self.copiedRowID == rowID else { return }
            self.copiedRowID = nil
        }
    }

    /// RN `useThreadFeedSettleAnchor` (`thread-feed/useThreadFeedSettleAnchor.ts:30-53`): when the latest run
    /// changes the previous run's opened fold closes; a run that goes from running to interrupted opens.
    /// Transient `nil` snapshots never clear `lastLatestRun` or wipe reader-opened folds.
    public func observeLatestRun(_ latest: ThreadFeedRun?) {
        guard let latest else { return }
        defer { lastLatestRun = latest }
        guard let previous = lastLatestRun, latest != previous else { return }
        if latest.runID != previous.runID {
            disclosure.expandedRunIDs.remove(previous.runID)
        } else if previous.status == .running, latest.status == .interrupted {
            disclosure.expandedRunIDs.insert(latest.runID)
        }
    }

    /// RN opens the fold that hides a message the reader jumps to (`ThreadFeed.tsx:364-374`).
    public func expandRun(_ runID: String) {
        disclosure.expandedRunIDs.insert(runID)
    }

    /// Shows a message a search opened: in Zen, and inside a folded turn.
    func reveal(_ messageID: String) {
        if revealedMessageID != messageID { revealedMessageID = messageID }
        guard let source = (cachedInput?.0 ?? cachedResolved)?.source, let runID = Self.foldRunID(hiding: messageID, in: source),
              !disclosure.expandedRunIDs.contains(runID) else { return }
        expandRun(runID)
    }

    /// The fold that hides this entry when it is closed. Folds are derived as `ThreadFeedPresenter` derives them.
    static func foldRunID(hiding entryID: String, in source: ThreadFeedSource) -> String? {
        let feed = ThreadFeedGrouping.groupAdjacentActivities(source.entries)
        let isWorking = source.activeWorkStartedAt != nil && source.latestRun?.status != .preparing
        return ThreadFeedRunFolds.derive(
            feed, latestRun: source.latestRun, runlessWorkActive: isWorking && source.runlessWorkActive,
            failedRunIDs: ThreadFeedRunFolds.failedRunIDs(feed, latestRun: source.latestRun), timingKnown: false
        ).values.first { $0.hiddenEntryIDs.contains(entryID) }?.runID
    }

    // MARK: - Inline File Diff Cache

    public func inlineFileDiffState(for itemID: String) -> ThreadInlineFileDiffState? {
        inlineFileDiffStates[itemID]
    }

    /// Marks `itemID` as loading if it is not already cached or in flight. Returns `true` when the caller
    /// should issue the network fetch. An `.empty` state recorded before turn settlement (`awaitingTurnSettlement`)
    /// allows re-fetching on re-expand or once the turn checkpoint arrives.
    @discardableResult
    public func beginInlineFileDiffLoad(
        for itemID: String,
        hasSettledCheckpoint: Bool = false,
        forceRetry: Bool = false
    ) -> Bool {
        guard !inFlightInlineDiffItemIDs.contains(itemID) else { return false }
        if !forceRetry {
            switch inlineFileDiffStates[itemID] {
            case .loaded, .loading:
                return false
            case .empty(_, let awaitingTurnSettlement):
                if !awaitingTurnSettlement {
                    return false
                }
                _ = hasSettledCheckpoint
            case .failed, .none:
                break
            }
        }
        inFlightInlineDiffItemIDs.insert(itemID)
        inlineFileDiffStates[itemID] = .loading
        return true
    }

    public func finishInlineFileDiffLoad(for itemID: String, state: ThreadInlineFileDiffState) {
        inFlightInlineDiffItemIDs.remove(itemID)
        inlineFileDiffStates[itemID] = state
    }

    public func cancelInlineFileDiffLoad(for itemID: String) {
        inFlightInlineDiffItemIDs.remove(itemID)
        if case .loading = inlineFileDiffStates[itemID] {
            inlineFileDiffStates.removeValue(forKey: itemID)
        }
    }

    public func resetInlineFileDiffCache() {
        inFlightInlineDiffItemIDs.removeAll()
        inlineFileDiffStates.removeAll()
    }
}


extension ThreadMessageItem {
    /// The item with the feed message's times where it has none of its own; the host's own times stay.
    func withFeedDates(createdAt: Date, updatedAt: Date) -> ThreadMessageItem {
        guard self.createdAt == nil || self.updatedAt == nil else { return self }
        var copy = self
        copy.createdAt = self.createdAt ?? createdAt
        copy.updatedAt = self.updatedAt ?? updatedAt
        return copy
    }
}
