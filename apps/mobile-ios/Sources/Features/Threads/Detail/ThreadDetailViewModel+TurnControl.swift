import Foundation
import Observation

/// Turn control, sync and notice state of one open thread.
@Observable
@MainActor
public final class ThreadTurnControlViewState {
    public internal(set) var control = ThreadTurnControlState()
    /// The run started, but its provider has not taken the message yet.
    public internal(set) var isProviderStarting = false
    /// Where the feed puts each steer among the rows of its run.
    var steerOrder = ThreadSteerOrderFacts.empty
    /// Why the host refused a queued message's "Steer now", by input id.
    public internal(set) var steerRefusals: [String: String] = [:]
    /// The thread is loaded and is being brought up to date.
    public internal(set) var isSyncing = false
    public internal(set) var busyAction: ThreadTurnAction?
    public internal(set) var actionError: String?
    /// The person chose to send without compacting first.
    public var keepsFullHistory = false
    /// The message that waits for /compact. The saved draft still holds it, and the composer does not take it back.
    @ObservationIgnored var heldDraft: (text: String, attachmentIDs: Set<String>)?
    @ObservationIgnored var syncRequest: UInt64 = 0

    public init() {}
}

public enum ThreadTurnAction: Sendable, Equatable {
    case retryProvider, pauseGoal, resumeGoal, clearGoal, pausePersistence, resumePersistence
}

@MainActor
extension ThreadDetailViewModel {
    private static let turnStates = ThreadDetailSideStates { ThreadTurnControlViewState() }

    public var turnControl: ThreadTurnControlViewState { Self.turnStates.state(for: self) }

    static func readyLiveClient(_ client: any GoatCoreClientProtocol) -> LiveGoatCoreClient? {
        if let live = client as? LiveGoatCoreClient { return live }
        guard let forwarding = client as? any GoatCoreClientForwarding, let ready = forwarding.readyForwardingTarget else { return nil }
        return readyLiveClient(ready)
    }

    /// Reads what the newest card and log say about the turn. Runs after every load and every live change.
    func applyTurnControl() {
        let state = turnControl
        if let live = Self.readyLiveClient(client) {
            let control = live.threadTurnControl(threadID: threadID, machineID: machineID) ?? ThreadTurnControlState()
            if state.control != control { state.control = control }
            let starting = live.isThreadProviderStarting(threadID: threadID, machineID: machineID) && streamingTail.messageID == nil
            if state.isProviderStarting != starting { state.isProviderStarting = starting }
        }
        refreshSteerOrder()
        let queued = Set(hostQueuedInputs.map(\.inputID))
        if state.steerRefusals.keys.contains(where: { !queued.contains($0) }) {
            state.steerRefusals = state.steerRefusals.filter { queued.contains($0.key) }
        }
        guard case .loaded(let detail) = loadState, detail.runState.phase == .running else { return }
        var next = detail.runState
        // A provider that has not started yet has no turn to steer; the message waits in the queue.
        if state.isProviderStarting || isCompactingContext || activeRunStopState != nil || isStoppingRun { next.canSteer = false }
        if runState != next { runState = next }
    }

    // MARK: Stop

    /// A Stop the host is still working on, whichever device sent it.
    var hostRunStopState: FloatingWorkingStatusInput.Stop? {
        guard let stop = turnControl.control.runStop, let active = activeRunIDForStop, stop.runID == active else { return nil }
        return stop.isUnresponsive ? .unresponsive : .stopping
    }

    // MARK: Compaction and starting

    /// The context is being compacted: the provider says so, or the turn is a /compact it has not reported yet.
    var isCompactingContext: Bool {
        guard case .loaded(let detail) = loadState else { return false }
        return Self.isCompacting(detail.feed)
    }

    nonisolated static func isCompacting(_ feed: ThreadFeedSource?) -> Bool {
        guard let feed, let run = feed.latestRun, run.status == .running else { return false }
        var reported = false
        var command = false
        for entry in feed.entries {
            switch entry {
            case .activity(let activity) where activity.kind == .compaction && activity.runID == run.runID:
                if activity.lifecycle == .inProgress { return true }
                reported = true
            case .message(let message) where message.item.role == .user && (message.runID == nil || message.runID == run.runID):
                // The first message of a turn is logged before its run starts, so it can carry no run.
                command = message.attachmentCount == 0
                    && message.item.body.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() == "/compact"
            default:
                continue
            }
        }
        return command && !reported
    }

    /// What the live row says in place of "Thinking".
    func turnStatusLabel(locale: Locale) -> String? {
        let isKorean = GoatL10n.isKoreanLocale(locale)
        if isCompactingContext { return isKorean ? "컨텍스트 압축 중" : "Compacting context" }
        guard turnControl.isProviderStarting else { return nil }
        guard let name = resolvedThreadProviderDriver.flatMap(ThreadProviderNames.name(driver:)) else { return isKorean ? "시작하는 중" : "Starting" }
        return isKorean ? "\(name) 시작하는 중" : "Starting \(name)"
    }

    // MARK: Steer

    /// Whether "Steer now" can work for this queued message.
    func canSteerQueued(_ input: ThreadQueuedInputSummary) -> Bool {
        guard canUseThreadOpsControl, !isMachineOffline, input.isFromPerson, !input.hasModelOverride else { return false }
        return runState.phase == .idle || runState.canSteer
    }

    // MARK: Sync

    /// The header's status line while messages load or catch up (RN threadContentPresentation.ts:58-67).
    func syncLabel(locale: Locale) -> String? {
        let isKorean = GoatL10n.isKoreanLocale(locale)
        switch loadState {
        case .idle, .loading: return isKorean ? "메시지 불러오는 중…" : "Loading messages…"
        case .failed: return nil
        case .loaded:
            guard turnControl.isSyncing || connection.phase == .connecting || connection.phase == .reconnecting else { return nil }
            return isKorean ? "메시지 동기화 중…" : "Syncing messages…"
        }
    }

    /// Refreshes in place and says so in the header once it takes longer than a moment.
    func refreshShowingSync(labelDelay: Duration = .milliseconds(300)) async {
        let state = turnControl
        state.syncRequest &+= 1
        let request = state.syncRequest
        let label = Task { @MainActor in
            if labelDelay > .zero { try? await Task.sleep(for: labelDelay) }
            guard !Task.isCancelled, state.syncRequest == request else { return }
            state.isSyncing = true
        }
        await refreshSilently(afterSave: false)
        label.cancel()
        if state.syncRequest == request { state.isSyncing = false }
    }

    /// Pull to refresh and Retry: repairs the connection first, then loads what the thread missed.
    public func refreshFromPull() async {
        let state = turnControl
        state.syncRequest &+= 1
        let request = state.syncRequest
        state.isSyncing = true
        if let live = Self.readyLiveClient(client) { await live.recoverThreadConnection(threadID: threadID, machineID: machineID) }
        if isDetailLoaded { await refreshSilently(afterSave: false) } else { await load() }
        if state.syncRequest == request { state.isSyncing = false }
    }

    // MARK: Provider wait

    /// The wait on the model to show, unless the thread shows newer work than the notice (RN providerWait.ts, silenceContradicted).
    var visibleProviderWait: ThreadProviderWait? {
        guard case .loaded(let detail) = loadState, let wait = turnControl.control.providerWait else { return nil }
        if let latest = detail.feed?.latestRun?.runID, latest != wait.runID { return nil }
        guard wait.state == .silent else { return wait }
        let running = detail.feed?.entries.contains { entry in
            if case .activity(let activity) = entry { return activity.lifecycle == .inProgress && activity.runID == wait.runID }
            return false
        } ?? false
        if running { return nil }
        let lastMessage = detail.messages.compactMap { $0.role == .assistant ? nil : $0.createdAt }.max()
        if let since = wait.since, let lastMessage, lastMessage > since.addingTimeInterval(5) { return nil }
        return wait
    }

    // MARK: Compact before send

    /// The history a plain send compacts first (RN contextWindow.ts, compactBeforeSendTokens), or nil when it sends as is.
    func compactBeforeSendTokens(now: Date = Date()) -> UInt64? {
        guard case .loaded(let detail) = loadState, detail.runState.phase == .idle, runState.phase == .idle,
              connection.phase == .connected, !isMachineOffline, editingQueuedEntry == nil,
              resolvedThreadProviderDriver == "claudeAgent",
              detail.providerSlashCommands.contains(where: { $0.name == "compact" }),
              hostQueuedInputs.isEmpty, !hasOpenApproval, !hasOpenUserInputRequest,
              let usage = contextUsageState.usage, usage.usedTokens >= 200_000,
              let updatedAt = usage.updatedAt, now.timeIntervalSince(updatedAt) >= 70 * 60 else { return nil }
        return usage.usedTokens
    }

    func compactsBeforeSending(_ text: String) -> Bool {
        guard !turnControl.keepsFullHistory, compactBeforeSendTokens() != nil else { return false }
        return text.range(of: #"^/compact(\s|$)"#, options: [.regularExpression, .caseInsensitive]) == nil
    }

    // MARK: Goal and Persistence mode

    var isPersistenceOn: Bool {
        composerConfig.optionSelections.contains { $0.id == "persistenceMode" && $0.value == .bool(true) }
    }

    /// Runs one control from the notices above the composer. A refusal stays visible in the notice.
    func perform(_ action: ThreadTurnAction) async {
        let state = turnControl
        guard state.busyAction == nil, let ops = client as? any GoatThreadOpsControlClientProtocol else { return }
        state.busyAction = action
        state.actionError = nil
        defer { state.busyAction = nil }
        do {
            switch action {
            case .retryProvider:
                _ = try await ops.retryThread(threadID: actionThreadID, skipSetup: nil, expectedRunID: state.control.providerWait?.runID)
            case .pauseGoal: state.control.goal = try await ops.controlThreadGoal(threadID: actionThreadID, action: .pause).goal
            case .resumeGoal: state.control.goal = try await ops.controlThreadGoal(threadID: actionThreadID, action: .resume).goal
            case .clearGoal: state.control.goal = try await ops.controlThreadGoal(threadID: actionThreadID, action: .clear).goal
            case .pausePersistence:
                guard let runID = activeRunIDForStop else { return }
                _ = try await ops.controlThreadPersistence(threadID: actionThreadID, action: .pause, expectedRunID: runID)
            case .resumePersistence:
                guard let runID = state.control.persistencePausedRunID else { return }
                _ = try await ops.controlThreadPersistence(threadID: actionThreadID, action: .resume, expectedRunID: runID)
            }
            await refreshSilently(afterSave: false)
        } catch {
            if !Self.isCancellation(error) { state.actionError = error.localizedDescription }
        }
    }
}

enum ThreadProviderNames {
    private static let names = [
        "claudeAgent": "Claude", "codex": "Codex", "cursor": "Cursor", "grok": "Grok", "opencode": "OpenCode",
        "antigravity": "Antigravity", "pi": "Pi",
    ]
    static func name(driver: String) -> String? { names[driver] }
}

extension LiveGoatCoreClient {
    /// The active run has started and nothing from its provider arrived yet.
    func isThreadProviderStarting(threadID: String, machineID: String?) -> Bool {
        guard let target = try? resolveReadPageTarget(threadID: threadID, machineID: machineID),
              let lines = historyPages.cachedParsedPage(scopedThreadID: target.cacheScopedID)?.lines else { return false }
        return Self.isProviderStarting(lines: lines)
    }

    static func isProviderStarting(lines: [[String: Any]]) -> Bool {
        let text = ThreadTurnControlState.text
        var activeRunID: String?, reached = false
        for line in lines {
            switch (line["type"] as? String) ?? "" {
            case "checkpoint":
                guard let fold = line["fold"] as? [String: Any] else { continue }
                activeRunID = text(fold["activeRunId"])
                reached = (fold["activeRunReachedEngine"] as? Bool) ?? true
            case "run.started":
                activeRunID = text(line["runId"])
                reached = false
            case "run.finished":
                activeRunID = nil
            case "input.delivered":
                if (line["outcome"] as? String) == "accepted", text(line["runId"]) == activeRunID { reached = true }
            case "item.completed":
                if ((line["item"] as? [String: Any])?["type"] as? String) != "user_message" { reached = true }
            default:
                continue
            }
        }
        return activeRunID != nil && !reached
    }
}
