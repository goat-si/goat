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
    @ObservationIgnored public let resolveDeliveryThread: (@MainActor @Sendable (_ threadID: String, _ machine: String?) -> ThreadDeliveryResolvedTarget?)?
    public let streamingTail = ThreadStreamingTailStore()
    public let modelAvailability = ComposerModelAvailability()
    /// Folds, groups and rows the reader opened; lives as long as this thread screen (RN `ThreadFeed.tsx:226-232`).
    public let feedState = ThreadFeedState()
    /// Every live refresh reads the newest page, so a running turn rests this long between two of them.
    static let liveRefreshRestMs: UInt64 = 500
    /// Coalesces live thread notifications targeting this view model without cancelling in-flight refreshes.
    @ObservationIgnored private let liveRefreshCoalescer = LiveRefreshCoalescer(minIntervalMs: liveRefreshRestMs)
    @ObservationIgnored private var lastOpenRequests: OpenRequests?
    /// Where the messages came from and how the connection does (`ThreadDetailViewModel+Open.swift`).
    public let opening = ThreadOpenStatus()

    /// The stored draft. The editor shows `composerText`, where a picked reference reads as a mention.
    public var draftText: String = "" {
        didSet { persistDraft() }
    }
    /// The message the next one quotes. It is part of the draft.
    public internal(set) var composerQuote: GoatQuotedMessage? {
        didSet { if composerQuote != oldValue { persistDraft() } }
    }
    let quoteReveal = GoatQuoteReveal()
    @ObservationIgnored var composerMentions = ComposerMentionText()
    public var sendErrorMessage: String?
    /// Each increase asks the thread screen to dismiss the keyboard (RN `collapseComposer`).
    public internal(set) var keyboardDismissRequests = 0
    /// Asks only the composer's own text view to give up the keyboard (RN `collapseComposer`).
    public internal(set) var composerBlurRequests = 0
    public var isModelPickerPresented: Bool = false
    public var stagedAttachments: [ComposerAttachmentItem] = [] {
        didSet {
            persistDraft()
            PhonePhotoThumbnails.shared.prepare(stagedAttachments)
        }
    }
    public var inlineAskDrafts: [String: String] = [:]
    /// Drafts of the pending question cards: request id, then question id (RN parent drafts, kept while paging).
    public var pendingQuestionDrafts: [String: [String: ThreadUserInputDraftAnswer]] = [:]
    /// A failed answer or dismissal, shown as an alert over the pending cards (RN "Could not send answer").
    public var pendingRequestError: ThreadPendingRequestError?
    public var scrollState: ThreadScrollAnchorState = ThreadScrollAnchorState()

    public internal(set) var isSending: Bool = false
    public internal(set) var isStoppingRun: Bool = false
    /// Photos and files that are not in the draft yet. Send waits for them.
    public var isStagingAttachments: Bool { activeStagingOperationCount > 0 || !attachmentImports.items.isEmpty }
    /// Photos and videos the picker handed over that are still being copied.
    let attachmentImports = ComposerAttachmentImports()
    /// The full-screen viewer a tap on a staged attachment opens.
    let attachmentPreview = ComposerAttachmentPreviewModel()
    public internal(set) var isLoadingOlderHistory: Bool = false
    public internal(set) var olderHistoryError: String?
    @ObservationIgnored var olderPages = ThreadOlderPagesState()
    /// Keeps the lines of this thread on the device as long as this screen has them.
    @ObservationIgnored var historyHold: ThreadHistoryHold?
    public internal(set) var inFlightOutboxIDs: Set<String> = []
    public internal(set) var inFlightDecisionIDs: Set<String> = []
    /// Approval requests the host reported as no longer open (settled on another device or closed by the agent).
    public internal(set) var closedApprovalDecisionIDs: Set<String> = []
    /// Proposed plans already approved or revised locally so stale snapshots never resurrect them.
    public internal(set) var settledProposedPlanStatusByID: [String: ThreadProposedPlanStatus] = [:]
    /// Usage-limit recovery cards already retried or dismissed locally.
    public internal(set) var dismissedUsageLimitIDs: Set<String> = []
    /// Human handoffs taken over locally (`handoff_take_over` writes no log line, so refreshes preserve `.opened`).
    public internal(set) var openedHumanHandoffIDs: Set<String> = []
    /// Open unconfirmed-message resend holds hydrated from `checkpoint.fold` + live `request.opened(kind: "resend")`.
    public internal(set) var openResendRequests: [ThreadResendRequestCard] = []
    /// Resend requests already resolved locally so stale refreshes do not resurrect the card.
    public internal(set) var resolvedResendRequestIDs: Set<String> = []
    public internal(set) var loadState: ThreadDetailLoadState = .idle {
        didSet {
            perfLoadStateMutationCount &+= 1
            cachedFeedDetail = nil
        }
    }
    public internal(set) var composerConfig: ComposerConfiguration = ComposerConfiguration()
    /// The scopes whose message still looks for its provider, see agreesToAIData.
    @ObservationIgnored var aiDataLookups: Set<String> = []
    public internal(set) var outboxEntries: [OutboxMessageEntry] = [] {
        didSet {
            cachedFeedDetail = nil
            syncOutboxAttachmentPins()
            followWaitingMessages()
        }
    }
    @ObservationIgnored private var cachedFeedDetail: ThreadDetailSnapshot?
    /// Changes when the small copies of waiting photos are ready.
    var waitingPicturesRevision = 0 {
        didSet { cachedFeedDetail = nil }
    }
    @ObservationIgnored internal var perfLoadStateMutationCount: Int = 0
    /// Attachment ids the outbox entries read, pinned in the draft store so a draft save never prunes them.
    var outboxPinnedAttachmentIDs: Set<String> = []
    /// Entries this process queued, each with the last snapshot request that started before it was queued. Only a
    /// snapshot requested later is authoritative for it; older ones in flight merge it back instead of dropping it.
    var locallyQueuedOutboxEntries: [LocallyQueuedOutboxEntry] = []
    /// Counts detail requests (load, refresh, stop, resume) in the order they start.
    var snapshotRequestCounter: UInt64 = 0
    var feedUpdateGeneration: UInt64 = 0
    @ObservationIgnored var heldFeedTitles: (key: String, index: CrossThreadTitleIndex)?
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
    /// True while Find has the composer's place. The screen keeps it in step with its find bar.
    var isFindOpen = false
    var isStartingSideChat = false
    /// Set by the composer bar when it can open a started side chat; /side and /btw stay dormant without it.
    public var canOpenSideChat = false
    public internal(set) var draftPersistenceError: String?
    public internal(set) var runState: ComposerRunState = .idle
    public internal(set) var connection: ComposerConnectionState = .connected
    public internal(set) var resumeFailureTitle: String?
    public internal(set) var isResuming: Bool = false
    public internal(set) var liveReconnectStartedAt: Date?
    var configWriteChain: Task<Void, Never>?
    /// The last configuration the host confirmed (load or a successful write); failed writes roll back to it.
    var confirmedComposerConfig: ComposerConfiguration = ComposerConfiguration()
    var hasAppliedDetail = false
    var configWriteGeneration: UInt64 = 0
    /// Number of in-flight `updateComposerConfiguration` writes; while > 0, snapshots must not overwrite `composerConfig`.
    var activeConfigWriteCount: Int = 0
    /// Snapshot request mark captured when a config write starts/confirms; older snapshots cannot snap back `composerConfig`.
    var lastConfigWriteSnapshotMark: UInt64 = 0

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
    /// Server upload IDs registered for staged attachments so removing them fires `delete_attachment_upload`.
    var uploadedAttachmentIDsByLocalID: [String: (transportEnvironmentID: String, uploadedAttachmentID: String)] = [:]
    /// Queue / checkpoint-revert / held-turn control state (S2-10).
    public internal(set) var hostQueuedInputs: [ThreadQueuedInputSummary] = []
    public internal(set) var queueRevision: UInt64?
    public internal(set) var isQueueMutating: Bool = false
    public internal(set) var lastCheckpointRevertResult: ThreadCheckpointRevertResult?
    public internal(set) var lastCheckpointRevertError: String?
    public internal(set) var isRevertingCheckpoint: Bool = false
    public internal(set) var heldNativeTurnID: String?
    public var isCheckpointRevertSheetPresented: Bool = false
    var pendingOptimisticMessages: [ThreadMessageItem] = []
    var recentlyConfirmedMessages: [ThreadMessageItem] = []
    /// What was sent from this screen, until the host's copies are shown.
    @ObservationIgnored var sentMessages = ThreadSentMessages()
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
    /// The item whose text was asked for again after a gap in its stream.
    @ObservationIgnored var streamResync: (itemID: String, at: ContinuousClock.Instant)?
    @ObservationIgnored var lastAppliedZeroRevDeltaSignature: (itemID: String?, offsetUTF16: UInt64?, text: String, isFinal: Bool)?
    var activeDeltaItemID: String?
    private final class SessionOpenedFlag: @unchecked Sendable {
        private let lock = NSLock()
        private var opened = false

        func claimOpen() -> Bool {
            lock.withLock {
                guard !opened else { return false }
                opened = true
                return true
            }
        }

        func releaseIfOpened() -> Bool {
            lock.withLock {
                guard opened else { return false }
                opened = false
                return true
            }
        }
    }

    @ObservationIgnored nonisolated let threadSessionBridge: RustThreadSessionBridge
    @ObservationIgnored nonisolated let sessionEnvironmentKey: String
    @ObservationIgnored nonisolated let sessionRawThreadID: String
    @ObservationIgnored nonisolated private let sessionOpenedFlag = SessionOpenedFlag()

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
        threadSessionBridge: RustThreadSessionBridge = .shared,
        resolveLinkedThread: (@MainActor @Sendable (_ threadID: String, _ currentEnvironmentID: String, _ currentThreadID: String) -> WorkspaceViewModel.LinkedThreadResolution)? = nil,
        resolveDeliveryThread: (@MainActor @Sendable (_ threadID: String, _ machine: String?) -> ThreadDeliveryResolvedTarget?)? = nil
    ) {
        self.fixedPreferences = preferences
        self.settingsPreferences = settingsPreferences
        self.draftStore = draftStore
        self.draftNotificationCenter = draftNotificationCenter
        self.threadSessionBridge = threadSessionBridge
        let resolvedEnv = machineID?.trimmingCharacters(in: .whitespacesAndNewlines)
        let scopedEnv = HostScopedThreadID.environmentID(from: threadID)
        self.sessionEnvironmentKey = (resolvedEnv?.isEmpty == false ? resolvedEnv! : (scopedEnv?.isEmpty == false ? scopedEnv! : "default"))
        self.sessionRawThreadID = HostScopedThreadID.rawThreadID(from: threadID)
        self.threadID = threadID
        self.machineID = machineID
        self.client = client
        self.renderContract = renderContract
        self.biometricAuthorizer = biometricAuthorizer
        self.resolveLinkedThread = resolveLinkedThread
        self.resolveDeliveryThread = resolveDeliveryThread
        // Listening first: the saved drafts load in the background and can arrive between the two.
        observeDraftStoreErrors()
        restoreDraft()
    }

    deinit {
        if let observer = draftStoreErrorObserver {
            draftNotificationCenter.removeObserver(observer)
        }
        if sessionOpenedFlag.releaseIfOpened() {
            _ = try? threadSessionBridge.closeThreadSession(
                environmentID: sessionEnvironmentKey,
                threadID: sessionRawThreadID
            )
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
        _ = waitingPicturesRevision
        if let cachedFeedDetail { return cachedFeedDetail }
        let built = ThreadQueuedMessages.feedDetail(detail, outbox: outboxEntries, sent: sentMessages)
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
        _ = await opening.filling?.value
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
            olderHistoryError = olderHistoryMessage(error)
            return false
        }
    }

    var awaitingQuestionAnswer: Bool {
        !ThreadPendingRequests.questions(in: messages).isEmpty
    }

    public var canSendDraft: Bool {
        (isDetailLoaded || sendsBeforeLoading)
            && opensForSending
            && !awaitingQuestionAnswer
            && !hidesOpenRequest
            && (!draftText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || !composerAttachments.isEmpty || !composerSecretChips.isEmpty)
            && !isSelectedModelUnavailable
            && !isSending
            // A queued message that is being edited keeps its own files and does not wait for those of the draft.
            && activeStagingOperationCount == 0 && pendingAttachmentImports.isEmpty
    }

    /// Shows what this device saved, then the newest page. `onFirstContent` runs once, when messages first appear.
    public func load(onFirstContent: (@MainActor () -> Void)? = nil) async {
        let nowMs = UInt64(max(0, (Date().timeIntervalSince1970 * 1000.0).rounded()))
        if sessionOpenedFlag.claimOpen() {
            _ = try? threadSessionBridge.openThreadSession(
                environmentID: sessionEnvironmentKey,
                threadID: sessionRawThreadID,
                nowMs: nowMs
            )
        }
        try? threadSessionBridge.setActiveSurface(
            .thread(environmentID: sessionEnvironmentKey, threadID: sessionRawThreadID)
        )
        explicitLoadGeneration &+= 1
        silentRefreshGeneration &+= 1
        let gen = explicitLoadGeneration, started = ContinuousClock.now
        let shown = loadState, hadMessages = isDetailLoaded
        if !hadMessages { loadState = .loading }
        let hold = opening.beginHold(), request = opening.beginRequest(announcesSync: true)
        defer { opening.endRequest(request) }
        // Before anything waits: the screen's other feeds ask for the same subscription right away.
        var release = (opening.client ?? Self.readyLiveClient(client))?.holdSubscription(threadID: threadID, machineID: machineID)
        defer { release?() }
        let requested = beginSnapshotRequest()
        var cachedPaint: Duration?
        func log(_ outcome: String, firstPage: Duration? = nil) {
            opening.client?.logThreadOpen(
                threadID: threadID, machineID: machineID, cachedPaint: cachedPaint, firstPage: firstPage, outcome: outcome
            )
        }
        do {
            try await resolveOpenClient()
            if release == nil { release = opening.client?.holdSubscription(threadID: threadID, machineID: machineID) }
            if !hadMessages, let saved = try? await opening.client?.savedThread(threadID: threadID, machineID: machineID),
               gen == explicitLoadGeneration {
                show(saved, requestedAt: requested)
                cachedPaint = ContinuousClock.now - started
                onFirstContent?()
            }
            // Without messages on screen the short page shows at once and the window behind it fills afterwards.
            let page = try await readOpenPage(over: hadMessages ? heldMessages : .nothing)
            guard gen == explicitLoadGeneration else {
                _ = opening.endHold(hold)
                return
            }
            show(page, requestedAt: requested)
            if !hadMessages, cachedPaint == nil { onFirstContent?() }
            settleOpening(hold, page: page)
            log(page.isFromHost ? "live" : "offline", firstPage: page.isFromHost ? ContinuousClock.now - started : nil)
        } catch {
            let refreshWaits = opening.endHold(hold) == true
            guard gen == explicitLoadGeneration else { return }
            // A cancelled request (a newer load, the stream, the view going away) is not a failure.
            if Self.isCancellation(error) {
                // Back to what was shown; a first load that was cancelled returns to idle, so the next appear loads.
                if !isDetailLoaded { if case .loading = shown { loadState = .idle } else { loadState = shown } }
                return
            }
            noteOpenFailure(error)
            log("failed")
            // The socket went away under the request and may be back already.
            if refreshWaits, opening.failure?.kind == .offline { requestLiveRefresh(debounceMs: 150) }
        }
    }

    /// Refreshes thread state in place without resetting `loadState` to `.loading` or tearing down the feed
    /// on transient errors (Audit-N2 P0-5, `RENDER-STABILITY-01`).
    /// `afterSave` false is a plain refresh (a host update, a return to the screen): nothing was saved, and RN shows a
    /// loaded thread whatever its resync reports (`threadContentPresentation.ts:23-25`), so a failure is only logged.
    public func refreshSilently(afterSave: Bool = true) async {
        await refreshInPlace(afterSave: afterSave, isAsked: false)
    }

    /// `isAsked`: the person waits for this refresh (a pull, Retry, a return to the screen), so it says when it takes long.
    func refreshInPlace(afterSave: Bool, isAsked: Bool) async {
        // The first page is still on its way and will bring what this refresh would.
        if !afterSave, opening.isFirstPagePending {
            opening.heldRefresh = true
            return
        }
        if !afterSave, !isAsked, case .failed = loadState, !retriesFailedLoad { return }
        silentRefreshGeneration &+= 1
        let explicitGen = explicitLoadGeneration
        let silentGen = silentRefreshGeneration
        let requested = beginSnapshotRequest()
        let request = opening.beginRequest(announcesSync: isAsked)
        defer { opening.endRequest(request) }
        do {
            let page = try await readOpenPage(over: heldMessages)
            guard explicitGen == explicitLoadGeneration, silentGen == silentRefreshGeneration else { return }
            show(page, requestedAt: requested)
        } catch {
            guard explicitGen == explicitLoadGeneration, silentGen == silentRefreshGeneration else { return }
            // A cancelled refresh is replaced by whatever cancelled it; it is never shown (L9 live run).
            if Self.isCancellation(error) { return }
            // The row above the composer names a failed refresh; a client without one says it here.
            if afterSave, isDetailLoaded, opening.client == nil {
                sendErrorMessage = GoatL10n.sourceText("Saved, but failed to refresh thread: \(error.localizedDescription)")
            }
            noteOpenFailure(error)
        }
    }

    /// Schedules a coalesced silent refresh of this thread. The events of a running turn are not `urgent` and share the
    /// pass after the rest. Everything else (a finished reply, the outbox, a connection that came back, an approval or a
    /// question) is read at once.
    public func requestLiveRefresh(debounceMs: UInt64 = 100, urgent: Bool = true) {
        // One page reads everything that arrives while the thread opens, so its events wait for one refresh together.
        if opening.isHolding {
            opening.heldRefresh = true
            return
        }
        liveRefreshCoalescer.schedule(debounceMs: debounceMs, urgent: urgent) { [weak self] in
            await self?.refreshSilently(afterSave: false)
        }
    }

    private struct OpenRequests: Equatable {
        var asks = 0, needsInput = false, needsDecision = false, childNeedsAnswer = false
    }

    /// True when the thread's card began or stopped waiting for an answer since the last live event.
    private func openRequestsChanged() -> Bool {
        guard let live = Self.readyLiveClient(client),
              let target = try? live.resolveReadPageTarget(threadID: threadID, machineID: machineID),
              let card = live.frames.threadList.lifecycleRecord(forScopedID: target.cacheScopedID) else { return false }
        let now = OpenRequests(
            asks: card.openAsks, needsInput: card.needsInput, needsDecision: card.hasOpenApprovalOrOtherRequest, childNeedsAnswer: card.hasChildAttention
        )
        defer { lastOpenRequests = now }
        return now != lastOpenRequests ?? OpenRequests()
    }

    /// Awaits any scheduled live refresh (used by deterministic tests).
    public func waitForLiveRefreshIdle() async {
        await opening.settling?.value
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
        if case .failed = loadState, opening.client != nil, matchesLiveThreadNotification(userInfo) {
            opening.heardSinceFailure = true
            requestLiveRefresh(debounceMs: 250, urgent: false)
            return
        }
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
        applyTurnControl()
        requestLiveRefresh(debounceMs: 100, urgent: openRequestsChanged())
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
                let paired = info["pairedEnvironmentId"] as? String
                if !validEnvs.contains(notifEnv), !(paired.map(validEnvs.contains) ?? false) {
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

}
