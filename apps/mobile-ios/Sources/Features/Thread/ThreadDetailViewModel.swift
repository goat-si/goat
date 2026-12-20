import Foundation
import Observation
import UniformTypeIdentifiers

@Observable
@MainActor
public final class ThreadDetailViewModel {
    nonisolated static let appStagingDirectoryName = "t3-composer-attachments"

    public let threadID: String
    public let machineID: String?
    public let client: any GoatCoreClientProtocol
    public let renderContract: ThreadFeedRenderContract
    public let biometricAuthorizer: any BiometricApprovalAuthorizer
    /// Cross-machine resolver for `goat-thread://v1/<id>` links across paired & fleet peer machines.
    @ObservationIgnored public let resolveLinkedThread: (@MainActor @Sendable (_ threadID: String, _ currentEnvironmentID: String, _ currentThreadID: String) -> WorkspaceViewModel.LinkedThreadResolution)?
    public let streamingTail = ThreadStreamingTailStore()
    /// Folds, groups and rows the reader opened; lives as long as this thread screen (RN `ThreadFeed.tsx:226-232`).
    public let feedState = ThreadFeedState()
    /// Coalesces live thread notifications targeting this view model without cancelling in-flight refreshes.
    @ObservationIgnored private let liveRefreshCoalescer = LiveRefreshCoalescer()

    public var draftText: String = "" {
        didSet { persistDraft() }
    }
    public var sendErrorMessage: String?
    /// Each increase asks the thread screen to dismiss the keyboard (RN `collapseComposer`).
    public internal(set) var keyboardDismissRequests = 0
    /// Asks only the composer's own text view to give up the keyboard (RN `collapseComposer`).
    public internal(set) var composerBlurRequests = 0
    public var isModelPickerPresented: Bool = false
    public var stagedAttachments: [ComposerAttachmentItem] = [] {
        didSet { persistDraft() }
    }
    public var inlineAskDrafts: [String: String] = [:]
    /// Drafts of the pending question cards: request id, then question id (RN parent drafts, kept while paging).
    public var pendingQuestionDrafts: [String: [String: ThreadUserInputDraftAnswer]] = [:]
    /// A failed answer or dismissal, shown as an alert over the pending cards (RN "Could not send answer").
    public var pendingRequestError: ThreadPendingRequestError?
    public var scrollState: ThreadScrollAnchorState = ThreadScrollAnchorState()

    public internal(set) var isSending: Bool = false
    public internal(set) var isStoppingRun: Bool = false
    public internal(set) var isStagingAttachments: Bool = false
    public internal(set) var isLoadingOlderHistory: Bool = false
    public internal(set) var olderHistoryError: String?
    public internal(set) var inFlightOutboxIDs: Set<String> = []
    public internal(set) var inFlightDecisionIDs: Set<String> = []
    /// Approval requests the host reported as no longer open (settled on another device or closed by the agent).
    public internal(set) var closedApprovalDecisionIDs: Set<String> = []
    public internal(set) var loadState: ThreadDetailLoadState = .idle {
        didSet {
            perfLoadStateMutationCount &+= 1
            cachedFeedDetail = nil
        }
    }
    public internal(set) var composerConfig: ComposerConfiguration = ComposerConfiguration()
    public internal(set) var outboxEntries: [OutboxMessageEntry] = [] {
        didSet {
            cachedFeedDetail = nil
            syncOutboxAttachmentPins()
        }
    }
    @ObservationIgnored private var cachedFeedDetail: ThreadDetailSnapshot?
    @ObservationIgnored internal var perfLoadStateMutationCount: Int = 0
    /// Attachment ids the outbox entries read, pinned in the draft store so a draft save never prunes them.
    var outboxPinnedAttachmentIDs: Set<String> = []
    /// Entries this process queued, each with the last snapshot request that started before it was queued. Only a
    /// snapshot requested later is authoritative for it; older ones in flight merge it back instead of dropping it.
    var locallyQueuedOutboxEntries: [LocallyQueuedOutboxEntry] = []
    /// Counts detail requests (load, refresh, stop, resume) in the order they start.
    var snapshotRequestCounter: UInt64 = 0
    var feedUpdateGeneration: UInt64 = 0
    /// The request number of the newest snapshot whose outbox was applied; older snapshots do not replace it.
    var lastAppliedOutboxRequest: UInt64 = 0
    private let fixedPreferences: ComposerPreferences?
    private let settingsPreferences: SettingsPreferences
    public var preferences: ComposerPreferences {
        fixedPreferences ?? ComposerPreferences(
            followUpBehavior: ComposerFollowUpBehavior(rawValue: settingsPreferences.document.resolvedFollowUpBehavior.rawValue) ?? .default,
            enterBehavior: settingsPreferences.document.resolvedComposerEnterBehavior
        )
    }
    /// Per environment + thread draft persistence (P5B2-01); nil keeps the draft in memory only.
    public let draftStore: ComposerDraftStore?
    let draftNotificationCenter: NotificationCenter
    @ObservationIgnored nonisolated(unsafe) var draftStoreErrorObserver: (any NSObjectProtocol)?
    var isRestoringDraft = false
    public internal(set) var sideChatAlert: ComposerAlert?
    public internal(set) var openedSideChat: ThreadSummary?
    /// Forked thread created from `/fork` or an assistant response footer's Fork button.
    public internal(set) var openedForkedThread: ThreadSummary?
    /// Active assistant `runID` currently forking (drives spinner on `ThreadMessageFooterView`).
    public internal(set) var forkingRunID: String?
    public internal(set) var isClearingSession: Bool = false
    public internal(set) var sessionActionAlert: ComposerAlert?
    /// Queued outbox entry currently being edited in the composer (RN `queuedRunEdit`).
    public internal(set) var editingQueuedEntry: OutboxMessageEntry?
    public internal(set) var isSavingQueuedEdit: Bool = false
    /// Unsent draft text stashed while editing a queued message so Cancel/Save restores it cleanly.
    @ObservationIgnored var stashedDraftBeforeQueuedEdit: String?
    /// One-shot focus + caret request observed by the composer editor (Hook 1, RN `ThreadDetailScreen.tsx:1372-1381`).
    public internal(set) var composerFocusRequest: ComposerFocusRequest?
    var composerFocusSequence: UInt64 = 0
    var isStartingSideChat = false
    /// Set by the composer bar when it can open a started side chat; /side and /btw stay dormant without it.
    public var canOpenSideChat = false
    public internal(set) var draftPersistenceError: String?
    public internal(set) var runState: ComposerRunState = .idle
    public internal(set) var connection: ComposerConnectionState = .connected
    public internal(set) var resumeFailureTitle: String?
    public internal(set) var isResuming: Bool = false
    public internal(set) var liveReconnectStartedAt: Date?
    private var configWriteChain: Task<Void, Never>?
    /// The last configuration the host confirmed (load or a successful write); failed writes roll back to it.
    var confirmedComposerConfig: ComposerConfiguration = ComposerConfiguration()
    var hasAppliedDetail = false
    private var configWriteGeneration: UInt64 = 0

    /// Explicit `load()` / `stopActiveRun()` generation is isolated from `silentRefreshGeneration`
    /// so confirming a send never cancels an active explicit `load()` and strands `loadState = .loading`.
    var explicitLoadGeneration: UInt64 = 0
    var silentRefreshGeneration: UInt64 = 0
    var detachedCountedMessageIDs: Set<String> = []
    struct AttachmentPreviewFingerprint: Hashable, Sendable {
        let name: String
        let sizeBytes: Int
    }

    var ownedStagedFileURLsByID: [String: URL] = [:]
    var pendingOptimisticMessages: [ThreadMessageItem] = []
    var recentlyConfirmedMessages: [ThreadMessageItem] = []
    /// Bounded local preview retention across server refreshes (including remote-forwarded sends
    /// whose host-minted `att_*` IDs differ from hub draft upload IDs, and 4+ Retina screenshots).
    @ObservationIgnored var sentAttachmentPreviewByID: [String: Data] = [:]
    @ObservationIgnored var sentAttachmentPreviewByFingerprint: [AttachmentPreviewFingerprint: Data] = [:]
    @ObservationIgnored var sentAttachmentPreviewOrder: [String] = []
    @ObservationIgnored var sentAttachmentPreviewTotalBytes: Int = 0
    static let maxSentAttachmentPreviewEntries = 24
    static let maxSentAttachmentPreviewTotalBytes = 64 * 1024 * 1024
    var activeStagingOperationCount: Int = 0
    var pendingStagingTasks: [Task<Void, Never>] = []
    var pendingCleanupTasks: [UUID: Task<Void, Never>] = [:]
    @ObservationIgnored var lastAppliedDeltaRevision: UInt64 = 0
    @ObservationIgnored var lastAppliedZeroRevDeltaSignature: (itemID: String?, offsetUTF16: UInt64?, text: String, isFinal: Bool)?
    var activeDeltaItemID: String?

    public init(
        threadID: String,
        machineID: String? = nil,
        client: any GoatCoreClientProtocol,
        renderContract: ThreadFeedRenderContract = .nativeDefault,
        biometricAuthorizer: any BiometricApprovalAuthorizer = FailClosedBiometricAuthorizer(),
        preferences: ComposerPreferences? = nil,
        settingsPreferences: SettingsPreferences = .app,
        draftStore: ComposerDraftStore? = nil,
        draftNotificationCenter: NotificationCenter = .default,
        resolveLinkedThread: (@MainActor @Sendable (_ threadID: String, _ currentEnvironmentID: String, _ currentThreadID: String) -> WorkspaceViewModel.LinkedThreadResolution)? = nil
    ) {
        self.fixedPreferences = preferences
        self.settingsPreferences = settingsPreferences
        self.draftStore = draftStore
        self.draftNotificationCenter = draftNotificationCenter
        self.threadID = threadID
        self.machineID = machineID
        self.client = client
        self.renderContract = renderContract
        self.biometricAuthorizer = biometricAuthorizer
        self.resolveLinkedThread = resolveLinkedThread
        restoreDraft()
        observeDraftStoreErrors()
    }

    deinit {
        if let observer = draftStoreErrorObserver {
            draftNotificationCenter.removeObserver(observer)
        }
    }

    /// Composite machine + thread identity used by SwiftUI `.task(id:)` so switching to an identical
    /// `threadID` on another machine always reloads cleanly.
    public var loadTaskKey: String {
        "\(machineID ?? "default")::\(threadID)"
    }


    public var streamingTailMessageID: String? {
        streamingTail.messageID
    }

    public var streamingTailText: String {
        streamingTail.text
    }

    /// The loaded thread as the feed shows it: queued outbox messages end it (RN renderMessageEntry.tsx:550-585).
    /// Cached per `(loadState, outboxEntries)` so typing in composer or scroll ticks never rebuild the snapshot.
    public var feedDetail: ThreadDetailSnapshot? {
        guard case .loaded(let detail) = loadState else { return nil }
        if outboxEntries.isEmpty { return detail }
        if let cachedFeedDetail { return cachedFeedDetail }
        let built = ThreadQueuedMessages.feedDetail(detail, outbox: outboxEntries)
        cachedFeedDetail = built
        return built
    }

    /// The feed's messages, queued ones last.
    public var messages: [ThreadMessageItem] {
        feedDetail?.messages ?? []
    }

    public var availableModels: [ComposerModelOption] {
        if case .loaded(let detail) = loadState {
            return detail.availableModels
        }
        return []
    }

    public var isStreamingActive: Bool {
        if case .loaded(let detail) = loadState {
            return detail.isStreamingActive || streamingTail.messageID != nil
        }
        return false
    }

    public var isMachineOffline: Bool {
        if case .loaded(let detail) = loadState {
            return detail.isMachineOffline
        }
        return false
    }

    public var isDetailLoaded: Bool {
        if case .loaded = loadState { return true }
        return false
    }

    public var hasMoreHistory: Bool {
        if case .loaded(let detail) = loadState { return detail.hasMoreHistory }
        return false
    }

    public var oldestHistorySeq: UInt64? {
        if case .loaded(let detail) = loadState { return detail.oldestHistorySeq }
        return nil
    }

    /// Loads omitted intermediate items for a deferred folded turn (`foldedTurns` `fromSeq..=toSeq`) via `read_page`.
    @discardableResult
    public func loadDeferredTurnWork(runID: String) async -> Bool {
        guard !isLoadingOlderHistory,
              case .loaded(let current) = loadState,
              let paginator = ThreadHistoryPaginationClientResolver.resolve(client) else {
            return false
        }
        isLoadingOlderHistory = true
        olderHistoryError = nil
        let explicitGen = explicitLoadGeneration
        let requested = beginSnapshotRequest()
        defer { isLoadingOlderHistory = false }
        do {
            guard let page = try await paginator.loadDeferredTurnWork(
                threadID: threadID,
                machineID: machineID ?? current.summary.machineID,
                runID: runID
            ) else {
                return false
            }
            guard explicitGen == explicitLoadGeneration else { return false }
            silentRefreshGeneration &+= 1
            applyLoadedDetail(page.detail, requestedAt: requested)
            return page.loadedLineCount > 0
        } catch {
            guard explicitGen == explicitLoadGeneration else { return false }
            if Self.isCancellation(error) { return false }
            olderHistoryError = error.localizedDescription
            return false
        }
    }

    /// Loads the next older page of log lines (`read_page` with `before: oldestHistorySeq`) and prepends
    /// them into `loadState` without resetting `feedState.disclosure`. Returns `true` when older lines loaded.
    @discardableResult
    public func loadOlderHistory(limit: Int = ThreadHistoryPageMerger.defaultPageLimit) async -> Bool {
        guard !isLoadingOlderHistory else { return false }
        guard case .loaded(let current) = loadState,
              current.hasMoreHistory,
              let beforeSeq = current.oldestHistorySeq,
              beforeSeq > 1,
              let paginator = ThreadHistoryPaginationClientResolver.resolve(client) else {
            return false
        }
        isLoadingOlderHistory = true
        olderHistoryError = nil
        let explicitGen = explicitLoadGeneration
        let requested = beginSnapshotRequest()
        defer { isLoadingOlderHistory = false }
        do {
            let page = try await paginator.loadOlderThreadHistory(
                threadID: threadID,
                machineID: machineID ?? current.summary.machineID,
                beforeSeq: beforeSeq,
                limit: limit
            )
            guard explicitGen == explicitLoadGeneration else { return false }
            silentRefreshGeneration &+= 1
            applyLoadedDetail(page.detail, requestedAt: requested)
            return page.loadedLineCount > 0
        } catch {
            guard explicitGen == explicitLoadGeneration else { return false }
            if Self.isCancellation(error) { return false }
            olderHistoryError = error.localizedDescription
            return false
        }
    }

    var awaitingQuestionAnswer: Bool {
        !ThreadPendingRequests.questions(in: messages).isEmpty
    }

    public var canSendDraft: Bool {
        isDetailLoaded
            && !awaitingQuestionAnswer
            && (!draftText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || !stagedAttachments.isEmpty)
            && !isSending
            && !isStagingAttachments
    }

    public func load() async {
        explicitLoadGeneration &+= 1
        silentRefreshGeneration &+= 1
        let gen = explicitLoadGeneration
        let shown = loadState
        loadState = .loading
        let requested = beginSnapshotRequest()
        do {
            let detail = try await client.loadThreadDetail(threadID: threadID, machineID: machineID)
            guard gen == explicitLoadGeneration else { return }
            applyLoadedDetail(detail, requestedAt: requested)
        } catch {
            guard gen == explicitLoadGeneration else { return }
            // A cancelled request (a newer load, the stream, the view going away) is not a failure.
            if Self.isCancellation(error) {
                // Back to what was shown; a first load that was cancelled returns to idle, so the next appear loads.
                if case .loading = shown { loadState = .idle } else { loadState = shown }
                return
            }
            loadState = .failed(error.localizedDescription)
        }
    }

    /// Refreshes thread state in place without resetting `loadState` to `.loading` or tearing down the feed
    /// on transient errors (Audit-N2 P0-5, `RENDER-STABILITY-01`).
    /// `afterSave` false is a plain refresh (a host update, a return to the screen): nothing was saved, and RN shows a
    /// loaded thread whatever its resync reports (`threadContentPresentation.ts:23-25`), so a failure is only logged.
    public func refreshSilently(afterSave: Bool = true) async {
        silentRefreshGeneration &+= 1
        let explicitGen = explicitLoadGeneration
        let silentGen = silentRefreshGeneration
        let requested = beginSnapshotRequest()
        do {
            let detail = try await client.loadThreadDetail(threadID: threadID, machineID: machineID)
            guard explicitGen == explicitLoadGeneration, silentGen == silentRefreshGeneration else { return }
            applyLoadedDetail(detail, requestedAt: requested)
        } catch {
            guard explicitGen == explicitLoadGeneration, silentGen == silentRefreshGeneration else { return }
            // A cancelled refresh is replaced by whatever cancelled it; it is never shown (L9 live run).
            if Self.isCancellation(error) { return }
            if case .loaded = loadState {
                if afterSave {
                    sendErrorMessage = "Saved, but failed to refresh thread: \(error.localizedDescription)"
                } else {
                    GoatCoreLog.info("Thread refresh failed; the loaded thread stays: \(error.localizedDescription)")
                }
            } else {
                loadState = .failed(error.localizedDescription)
            }
        }
    }

    /// Schedules a coalesced silent refresh when live thread events arrive for this thread.
    public func requestLiveRefresh(debounceMs: UInt64 = 100) {
        liveRefreshCoalescer.schedule(debounceMs: debounceMs) { [weak self] in
            await self?.refreshSilently(afterSave: false)
        }
    }

    /// Awaits any scheduled live refresh (used by deterministic tests).
    public func waitForLiveRefreshIdle() async {
        await liveRefreshCoalescer.waitForIdle()
    }

    /// True when the backing client supports `fork_thread` and this thread is online and loaded.
    public var canForkThread: Bool {
        isDetailLoaded
            && !isMachineOffline
            && connection.phase == .connected
            && ThreadSessionActionsClientResolver.resolve(client) != nil
    }

    /// True when the backing client supports `clear_session` on this local, connected thread.
    public var canClearSession: Bool {
        let rawThreadID = HostScopedThreadID.rawThreadID(from: threadID)
        return isDetailLoaded
            && !isMachineOffline
            && connection.phase == .connected
            && editingQueuedEntry == nil
            && Self.parseRemoteThreadID(rawThreadID) == nil
            && !ThreadFloatingControlLogic.isRemoteMachineThread(threadID)
            && !ThreadFloatingControlLogic.isRemoteMachineThread(rawThreadID)
            && ThreadSessionActionsClientResolver.resolve(client) != nil
    }

    /// Handles a `.goatLiveThreadDidChange` notification: applies non-final coalesced streaming
    /// deltas inline without firing a `read_page` RPC storm, and coalesces a full silent refresh
    /// on final deltas or structural thread/card updates. Deduplicates by monotonic `deltaRevision`
    /// (or exact `(itemID, offsetUTF16, text, isFinal)` tuple when `revision == 0`) so multiple
    /// observers (`GoatAppRootView` + `ThreadScreenFocusEffects`) never double-append.
    public func handleLiveThreadNotification(_ userInfo: [AnyHashable: Any]?) {
        guard isDetailLoaded, matchesLiveThreadNotification(userInfo) else { return }
        if let deltaText = userInfo?["deltaText"] as? String,
           let deltaIsFinal = userInfo?["deltaIsFinal"] as? Bool
        {
            let revision = (userInfo?["deltaRevision"] as? UInt64) ?? 0
            let rawItemID = (userInfo?["deltaItemId"] as? String)?
                .trimmingCharacters(in: .whitespacesAndNewlines)
            let normalizedItemID = rawItemID?.isEmpty == false ? rawItemID : nil
            let offsetUTF16 = userInfo?["deltaOffsetUtf16"] as? UInt64
            if revision > 0 {
                // Allow a new turn/item starting at offset 0 (or post-reconnect revision reset) without dropping chunks.
                if offsetUTF16 == 0, let normalizedItemID, normalizedItemID != activeDeltaItemID {
                    lastAppliedDeltaRevision = 0
                }
                guard revision > lastAppliedDeltaRevision else { return }
                lastAppliedDeltaRevision = revision
                lastAppliedZeroRevDeltaSignature = nil
            } else {
                if let prev = lastAppliedZeroRevDeltaSignature,
                   prev.itemID == normalizedItemID,
                   prev.offsetUTF16 == offsetUTF16,
                   prev.text == deltaText,
                   prev.isFinal == deltaIsFinal
                {
                    return
                }
                lastAppliedZeroRevDeltaSignature = (
                    itemID: normalizedItemID,
                    offsetUTF16: offsetUTF16,
                    text: deltaText,
                    isFinal: deltaIsFinal
                )
            }
            if !deltaText.isEmpty {
                applyStreamingDelta(deltaText, offsetUTF16: offsetUTF16, itemID: normalizedItemID)
            }
            if deltaIsFinal {
                finalizeStreamingTail()
                lastAppliedDeltaRevision = 0
                lastAppliedZeroRevDeltaSignature = nil
                requestLiveRefresh(debounceMs: 100)
            }
            return
        }
        requestLiveRefresh(debounceMs: 100)
    }

    /// Handles a `.goatPendingOutboxDidChange` notification when the Rust outbox drains, retries,
    /// delivers, or cancels queued entries affecting this thread.
    public func handlePendingOutboxNotification(_ userInfo: [AnyHashable: Any]?) {
        guard isDetailLoaded else { return }
        if let info = userInfo, !info.isEmpty {
            let affectedScoped = (info[PendingOutboxNotificationKey.affectedThreadIDs] as? [String]) ?? []
            let affectedRaw = (info[PendingOutboxNotificationKey.affectedRawThreadIDs] as? [String]) ?? []
            let affectedEnvs = (info[PendingOutboxNotificationKey.affectedEnvironmentIDs] as? [String]) ?? []
            let hasScopeFilter = !affectedScoped.isEmpty || !affectedRaw.isEmpty
            if hasScopeFilter {
                let myRaw = HostScopedThreadID.rawThreadID(from: threadID)
                let myRemote = Self.parseRemoteThreadID(myRaw)
                let myInnerRaw = myRemote?.innerThreadID ?? myRaw
                let matchedThread = affectedScoped.contains(threadID)
                    || affectedRaw.contains(myRaw)
                    || affectedRaw.contains(myInnerRaw)
                guard matchedThread else { return }
                if !affectedEnvs.isEmpty, let myEnv = resolvedEnvironmentIDForNotificationMatching() {
                    let allowedEnvs = Set([myEnv, myRemote?.nodeID].compactMap { $0 })
                    if allowedEnvs.isDisjoint(with: Set(affectedEnvs)) {
                        return
                    }
                }
            } else if (info[PendingOutboxNotificationKey.hasNewThreadChanges] as? Bool) == true {
                return
            }
        }
        requestLiveRefresh(debounceMs: 80)
    }

    /// Returns true when a `.goatLiveThreadDidChange` notification targets this view model's thread,
    /// including fleet-relayed `goat2-remote:<nodeId>:<rawThreadId>` threads whose hub deltas carry
    /// the inner wire thread ID on the hub's transport `environmentId`.
    public func matchesLiveThreadNotification(_ userInfo: [AnyHashable: Any]?) -> Bool {
        guard let info = userInfo else { return false }
        let notifScoped = (info["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
        let notifRaw = (info["rawThreadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
            ?? notifScoped.map { HostScopedThreadID.rawThreadID(from: $0) }
        guard let notifRaw, !notifRaw.isEmpty else { return false }
        let myRaw = HostScopedThreadID.rawThreadID(from: threadID)
        let myRemote = Self.parseRemoteThreadID(myRaw)
        let notifRemote = Self.parseRemoteThreadID(notifRaw)

        let threadMatches: Bool
        if notifRaw == myRaw || notifScoped == threadID {
            threadMatches = true
        } else if let myRemote {
            if let notifRemote {
                threadMatches = notifRemote.nodeID == myRemote.nodeID && notifRemote.innerThreadID == myRemote.innerThreadID
            } else {
                threadMatches = notifRaw == myRemote.innerThreadID
            }
        } else if let notifRemote {
            threadMatches = notifRemote.innerThreadID == myRaw
        } else {
            threadMatches = false
        }
        guard threadMatches else { return false }

        if let notifEnv = (info["environmentId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
           !notifEnv.isEmpty
        {
            if let myEnv = resolvedEnvironmentIDForNotificationMatching(), !myEnv.isEmpty {
                var validEnvs: Set<String> = [myEnv]
                if let scopedEnv = HostScopedThreadID.environmentID(from: threadID), !scopedEnv.isEmpty {
                    validEnvs.insert(scopedEnv)
                }
                if let remoteNode = myRemote?.nodeID {
                    validEnvs.insert(remoteNode)
                }
                if !validEnvs.contains(notifEnv) {
                    return false
                }
            }
        }
        return true
    }

    private func resolvedEnvironmentIDForNotificationMatching() -> String? {
        if let explicit = machineID?.trimmingCharacters(in: .whitespacesAndNewlines), !explicit.isEmpty {
            return explicit
        }
        if let scopedEnv = HostScopedThreadID.environmentID(from: threadID), !scopedEnv.isEmpty {
            return scopedEnv
        }
        if case .loaded(let detail) = loadState, !detail.summary.machineID.isEmpty {
            return detail.summary.machineID
        }
        return nil
    }

    private static func parseRemoteThreadID(_ raw: String) -> (nodeID: String, innerThreadID: String)? {
        guard raw.hasPrefix("goat2-remote:") else { return nil }
        let rest = raw.dropFirst("goat2-remote:".count)
        guard let colon = rest.firstIndex(of: ":") else { return nil }
        let rawNode = String(rest[..<colon])
        let nodeID = (rawNode.removingPercentEncoding ?? rawNode).trimmingCharacters(in: .whitespacesAndNewlines)
        let inner = String(rest[rest.index(after: colon)...]).trimmingCharacters(in: .whitespacesAndNewlines)
        guard !nodeID.isEmpty, !inner.isEmpty else { return nil }
        return (nodeID, inner)
    }

    // MARK: - Session Actions (`fork_thread`, `clear_session`, `edit_queued`)

    @discardableResult
    public func forkThread(runID: String? = nil) async -> ThreadSummary? {
        guard forkingRunID == nil else { return nil }
        guard let actions = ThreadSessionActionsClientResolver.resolve(client) else {
            sessionActionAlert = ComposerAlert(title: "Could not fork thread", message: "Forking is unavailable on this host.")
            return nil
        }
        let sentinel = runID ?? "__thread__"
        forkingRunID = sentinel
        sessionActionAlert = nil
        defer { forkingRunID = nil }
        do {
            let title: String?
            if case .loaded(let detail) = loadState, !detail.summary.title.isEmpty {
                title = detail.summary.title
            } else {
                title = nil
            }
            let forked = try await actions.forkThread(threadID: threadID, runID: runID, title: title)
            openedForkedThread = forked
            return forked
        } catch {
            sessionActionAlert = ComposerAlert(title: "Could not fork thread", message: error.localizedDescription)
            return nil
        }
    }

    @discardableResult
    public func clearSession() async -> Bool {
        guard !isClearingSession else { return false }
        guard let actions = ThreadSessionActionsClientResolver.resolve(client) else {
            sessionActionAlert = ComposerAlert(title: "Could not clear the session", message: "Clearing the session is unavailable on this host.")
            return false
        }
        isClearingSession = true
        sessionActionAlert = nil
        defer { isClearingSession = false }
        let requested = beginSnapshotRequest()
        do {
            let detail = try await actions.clearThreadSession(threadID: threadID)
            silentRefreshGeneration &+= 1
            applyLoadedDetail(detail, requestedAt: requested)
            return true
        } catch {
            sessionActionAlert = ComposerAlert(title: "Could not clear the session", message: error.localizedDescription)
            return false
        }
    }

    public func consumeOpenedForkedThread() {
        openedForkedThread = nil
    }

    public func dismissSessionActionAlert() {
        sessionActionAlert = nil
    }

    public func beginEditingQueuedMessage(_ entry: OutboxMessageEntry) {
        if editingQueuedEntry == nil {
            stashedDraftBeforeQueuedEdit = draftText
        }
        editingQueuedEntry = entry
        draftText = entry.text
        requestComposerFocus()
    }

    public func cancelEditingQueuedMessage() {
        guard let entry = editingQueuedEntry else { return }
        editingQueuedEntry = nil
        let stashed = stashedDraftBeforeQueuedEdit
        stashedDraftBeforeQueuedEdit = nil
        if draftText == entry.text {
            draftText = stashed ?? ""
        }
    }

    @discardableResult
    public func saveEditedQueuedMessage() async -> Bool {
        guard let entry = editingQueuedEntry, !isSavingQueuedEdit else { return false }
        let trimmed = draftText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            sendErrorMessage = "Queued message text cannot be empty."
            return false
        }
        isSavingQueuedEdit = true
        sendErrorMessage = nil
        defer { isSavingQueuedEdit = false }
        do {
            let updated: OutboxMessageEntry
            if let actions = ThreadSessionActionsClientResolver.resolve(client) {
                updated = try await actions.editQueuedMessage(threadID: threadID, entryID: entry.id, newText: trimmed)
            } else {
                updated = OutboxMessageEntry(
                    id: entry.id,
                    threadID: entry.threadID,
                    text: trimmed,
                    attachments: entry.attachments,
                    createdAt: entry.createdAt,
                    waitReason: entry.waitReason,
                    status: entry.status
                )
            }
            let mergedEntry = OutboxMessageEntry(
                id: updated.id,
                threadID: updated.threadID,
                text: updated.text,
                attachments: updated.attachments.isEmpty ? entry.attachments : updated.attachments,
                createdAt: entry.createdAt,
                waitReason: updated.waitReason,
                status: updated.status
            )
            // Never re-insert a zombie entry if the queued message already drained or was cancelled while awaiting.
            if outboxEntries.contains(where: { $0.id == mergedEntry.id }) {
                outboxEntries = ThreadQueuedMessages.replacingEntry(mergedEntry, in: outboxEntries)
                locallyQueuedOutboxEntries = locallyQueuedOutboxEntries.map { local in
                    local.entry.id == mergedEntry.id
                        ? LocallyQueuedOutboxEntry(entry: mergedEntry, queuedAfter: local.queuedAfter)
                        : local
                }
            }
            editingQueuedEntry = nil
            let stashed = stashedDraftBeforeQueuedEdit
            stashedDraftBeforeQueuedEdit = nil
            draftText = stashed ?? ""
            return true
        } catch {
            sendErrorMessage = error.localizedDescription
            return false
        }
    }

    /// Swift task cancellation, a cancelled URL request, or the calling task cancelled while it waited.
    static func isCancellation(_ error: any Error) -> Bool {
        if error is CancellationError || Task.isCancelled { return true }
        if let urlError = error as? URLError, urlError.code == .cancelled { return true }
        return false
    }

    /// Sends the draft. While a turn runs the tap steers or queues per the follow-up preference and the
    /// long-press alternate picks the other (RN `use-thread-composer-state.ts:815-867`).
    /// Returns whether the message went out (dispatched, or queued in the outbox), so the caller follows up on the
    /// send itself and never on whatever the draft holds after it (RN ThreadDetailScreen.tsx:1295-1333).
    @discardableResult
    public func sendDraft(action: ComposerSendAction = .primary) async -> Bool {
        if editingQueuedEntry != nil {
            return await saveEditedQueuedMessage()
        }
        guard !isSending, !isStagingAttachments else { return false }
        // A simultaneous approval permits drafting feedback, never bypassing a pending question.
        guard !awaitingQuestionAnswer else { return false }
        guard case .loaded(let loadedDetail) = loadState else {
            sendErrorMessage = "Cannot send while thread is not loaded."
            return false
        }
        if let scopedMachineID = machineID, loadedDetail.summary.machineID != scopedMachineID {
            sendErrorMessage = "Thread belongs to a different host."
            return false
        }
        let rawDraft = draftText
        let trimmed = rawDraft.trimmingCharacters(in: .whitespacesAndNewlines)
        let attachmentsSnapshot = stagedAttachments
        guard !trimmed.isEmpty || !attachmentsSnapshot.isEmpty else { return false }
        if let side = ComposerSideChatCommand.parse(rawDraft) {
            await startSideChat(side)
            return false
        }

        if isMachineOffline {
            return await enqueueSnapshotToOutbox(rawDraft: rawDraft, trimmed: trimmed, attachments: attachmentsSnapshot)
        }

        let dispatchMode = ComposerSendPresentation.dispatchMode(trailingControlInput, action: action)
        // The saved copies stay while this send reads them, whatever is typed meanwhile.
        pinDraftAttachments(attachmentsSnapshot)
        defer { unpinDraftAttachments(attachmentsSnapshot) }
        isSending = true
        sendErrorMessage = nil
        draftText = ""
        stagedAttachments = []
        defer { isSending = false }

        // Optimistic user message ensures the utterance never vanishes during network latency (Audit-N2 P1-4).
        let optimisticID = "optimistic-\(UUID().uuidString)"
        let attachmentSuffix = attachmentsSnapshot.isEmpty
            ? ""
            : "\n\nAttachments: " + attachmentsSnapshot.map(\.fileName).joined(separator: ", ")
        let optimisticMessage = ThreadMessageItem(
            id: optimisticID,
            role: .user,
            authorLabel: "You",
            body: trimmed + attachmentSuffix,
            timestampLabel: "Sending…",
            isStreaming: false,
            localTime: .sending
        )
        pendingOptimisticMessages.append(optimisticMessage)
        upsertMessage(optimisticMessage, countAsUnread: false)

        do {
            let result = try await client.dispatchMessage(
                threadID: threadID,
                text: trimmed,
                attachments: attachmentsSnapshot,
                configuration: composerConfig,
                dispatchMode: dispatchMode
            )
            let appended = result.message
            runState = result.runState
            // Bump ONLY silentRefreshGeneration (never explicitLoadGeneration, so concurrent load() finishes cleanly).
            silentRefreshGeneration &+= 1
            pendingOptimisticMessages.removeAll { $0.id == optimisticID }
            recordSentAttachmentPreviews(from: appended)
            recordRecentlyConfirmed(appended)
            replaceOptimisticMessage(optimisticID: optimisticID, with: appended)
            deleteOwnedStagedFiles(for: attachmentsSnapshot)
            return true
        } catch GoatCoreError.environmentOffline {
            pendingOptimisticMessages.removeAll { $0.id == optimisticID }
            removeMessage(id: optimisticID)
            do {
                let queued = try await client.queueOutboxMessage(
                    threadID: threadID,
                    text: trimmed,
                    attachments: attachmentsSnapshot
                )
                locallyQueuedOutboxEntries.append(LocallyQueuedOutboxEntry(entry: queued, queuedAfter: snapshotRequestCounter))
                outboxEntries.append(queued)
                sendErrorMessage = "Host offline. Queued in outbox for retry."
                return true
            } catch {
                restoreFailedDraft(rawDraft: rawDraft, attachments: attachmentsSnapshot, error: error)
                return false
            }
        } catch {
            pendingOptimisticMessages.removeAll { $0.id == optimisticID }
            removeMessage(id: optimisticID)
            restoreFailedDraft(rawDraft: rawDraft, attachments: attachmentsSnapshot, error: error)
            return false
        }
    }

    public func queueCurrentDraftToOutbox() async {
        guard !isSending, !isStagingAttachments else { return }
        guard case .loaded(let loadedDetail) = loadState else {
            sendErrorMessage = "Cannot queue while thread is not loaded."
            return
        }
        if let scopedMachineID = machineID, loadedDetail.summary.machineID != scopedMachineID {
            sendErrorMessage = "Thread belongs to a different host."
            return
        }
        let rawDraft = draftText
        let trimmed = rawDraft.trimmingCharacters(in: .whitespacesAndNewlines)
        let attachmentsSnapshot = stagedAttachments
        guard !trimmed.isEmpty || !attachmentsSnapshot.isEmpty else { return }
        await enqueueSnapshotToOutbox(rawDraft: rawDraft, trimmed: trimmed, attachments: attachmentsSnapshot)
    }

    @discardableResult
    func enqueueSnapshotToOutbox(
        rawDraft: String,
        trimmed: String,
        attachments: [ComposerAttachmentItem]
    ) async -> Bool {
        isSending = true
        sendErrorMessage = nil
        pinDraftAttachments(attachments)
        defer { unpinDraftAttachments(attachments) }
        // Clear draft & attachments BEFORE suspending so newer edits typed mid-flight are never wiped.
        draftText = ""
        stagedAttachments = []
        defer { isSending = false }

        do {
            let entry = try await client.queueOutboxMessage(
                threadID: threadID,
                text: trimmed,
                attachments: attachments
            )
            // The outbox entry keeps the files pinned from here (outboxEntries didSet).
            locallyQueuedOutboxEntries.append(LocallyQueuedOutboxEntry(entry: entry, queuedAfter: snapshotRequestCounter))
            outboxEntries.append(entry)
            return true
        } catch {
            restoreFailedDraft(rawDraft: rawDraft, attachments: attachments, error: error)
            return false
        }
    }

    public func retryOutboxEntry(id: String) async {
        guard !inFlightOutboxIDs.contains(id) else { return }
        inFlightOutboxIDs.insert(id)
        sendErrorMessage = nil
        defer { inFlightOutboxIDs.remove(id) }

        let attachmentsSnapshot = outboxEntries.first(where: { $0.id == id })?.attachments ?? []

        do {
            let sent = try await client.retryOutboxMessage(entryID: id)
            silentRefreshGeneration &+= 1
            recordRecentlyConfirmed(sent)
            locallyQueuedOutboxEntries.removeAll { $0.entry.id == id }
            outboxEntries.removeAll { $0.id == id }
            upsertMessage(sent, countAsUnread: false)
            deleteOwnedStagedFiles(for: attachmentsSnapshot)
        } catch {
            sendErrorMessage = error.localizedDescription
        }
    }

    public func cancelOutboxEntry(id: String) async {
        guard !inFlightOutboxIDs.contains(id) else { return }
        inFlightOutboxIDs.insert(id)
        sendErrorMessage = nil
        defer { inFlightOutboxIDs.remove(id) }

        let attachmentsSnapshot = outboxEntries.first(where: { $0.id == id })?.attachments ?? []

        do {
            try await client.cancelOutboxMessage(entryID: id)
            locallyQueuedOutboxEntries.removeAll { $0.entry.id == id }
            outboxEntries.removeAll { $0.id == id }
            if editingQueuedEntry?.id == id {
                cancelEditingQueuedMessage()
            }
            deleteOwnedStagedFiles(for: attachmentsSnapshot)
        } catch {
            sendErrorMessage = error.localizedDescription
        }
    }

    public func stopActiveRun() async {
        guard !isStoppingRun else { return }
        isStoppingRun = true
        explicitLoadGeneration &+= 1
        silentRefreshGeneration &+= 1
        let gen = explicitLoadGeneration
        defer { isStoppingRun = false }
        let requested = beginSnapshotRequest()
        do {
            let detail = try await client.stopThreadRun(threadID: threadID)
            guard gen == explicitLoadGeneration else { return }
            applyLoadedDetail(detail, requestedAt: requested)
        } catch {
            sendErrorMessage = error.localizedDescription
        }
    }

    /// Applies on tap (U3-33): the choice shows at once, writes reach the host one at a time in tap order, and only
    /// the newest write's answer (or its failure) changes the shown configuration.
    public func updateComposerConfiguration(_ next: ComposerConfiguration) async {
        configWriteGeneration &+= 1
        let generation = configWriteGeneration
        composerConfig = next
        let previous = configWriteChain
        let write = Task { @MainActor [client, threadID] in
            await previous?.value
            do {
                let saved = try await client.updateComposerConfiguration(threadID: threadID, configuration: next)
                self.confirmedComposerConfig = saved
                if generation == self.configWriteGeneration { self.composerConfig = saved }
            } catch {
                if generation == self.configWriteGeneration { self.composerConfig = self.confirmedComposerConfig }
                self.sendErrorMessage = error.localizedDescription
            }
        }
        configWriteChain = write
        await write.value
    }
}
