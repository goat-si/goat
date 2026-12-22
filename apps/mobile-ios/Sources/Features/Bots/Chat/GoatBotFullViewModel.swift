import Foundation
import Observation

/// Owner of every GOAT Bot chat and bot Home state and guard. Views render it and call its intents.
@Observable
@MainActor
public final class GoatBotFullViewModel {
    public enum LoadPhase: Equatable, Sendable {
        case idle
        case loading
        case loaded
        case failed(String)
    }

    public enum HomePhase: Equatable, Sendable {
        case idle
        case loading
        case loaded
        case failed
    }

    // MARK: Chat state

    public internal(set) var bots: [GoatBotFullBot] = []
    public internal(set) var bot: GoatBotFullBot?
    public internal(set) var chats: [GoatBotChat] = []
    public internal(set) var chatID: String?
    public internal(set) var loadPhase: LoadPhase = .idle
    public internal(set) var rows: [GoatBotChatRow] = []
    public internal(set) var feedItems: [GoatBotFeedItem] = []
    /// Full chat list items including the `"New"` unread divider item (RN `GoatBotChatItem`).
    public internal(set) var chatListItems: [GoatBotChatListItem] = []
    /// Only replies containing cards need a segmented presentation during streaming.
    var cardReplies: [String: [GoatBotReplyPart]] = [:]
    /// Ordinary replies use the existing block cache once streaming finishes.
    public internal(set) var markdownByRowID: [String: [MarkdownBlock]] = [:]
    /// A recoverable failure while rows stay on screen.
    public internal(set) var banner: String?
    public internal(set) var liveStatus: GoatBotLivePhase?
    public internal(set) var turnRunning = false
    public internal(set) var stopPending = false
    public var composerText = "" {
        didSet { syncDismissedTrigger() }
    }
    public internal(set) var presentedArtifact: GoatBotArtifactRef?
    public internal(set) var pendingCloseChatID: String?
    public internal(set) var attachments: [ComposerAttachmentItem] = []
    public internal(set) var attachmentAlert: GoatBotAlertMessage?
    public internal(set) var alert: GoatBotAlertMessage?
    public internal(set) var pendingMemoryReset = false
    public internal(set) var resetBusy = false
    /// Active provider/model/effort configuration for the bot's composer model picker.
    public internal(set) var activeModelState: GoatBotModelState?
    public var isModelPickerPresented = false
    /// Optional Pen HTTP loader for host-managed custom bot avatar images (`/api/bots/avatars/...`).
    public var loadAvatar: BotAvatarImageLoader?
    /// Optional workspace refresh hook run in place when retrying an unresolved roster.
    public var onRetryWorkspaceRefresh: (@MainActor () async -> Void)?

    // MARK: Approvals

    public internal(set) var approvals: [GoatBotApproval] = []
    public internal(set) var approvalsInFlight: Set<String> = []
    public internal(set) var closedApprovalIDs: Set<String> = []
    public internal(set) var approvalErrors: [String: String] = [:]

    // MARK: Structured Questions (S1-03)

    public internal(set) var questions: [GoatBotQuestionRequest] = []
    public internal(set) var questionDrafts: [String: [String: ThreadUserInputDraftAnswer]] = [:]
    public internal(set) var questionsInFlight: Set<String> = []
    public internal(set) var closedQuestionIDs: Set<String> = []
    public internal(set) var questionErrors: [String: String] = [:]
    public internal(set) var composerFocusRequestRevision = 0

    // MARK: Bot Proposals (B18-BOT-02)

    public internal(set) var proposals: [GoatBotProposal] = []
    public internal(set) var canResolveProposals = true
    public internal(set) var proposalsInFlight: Set<String> = []
    public internal(set) var settledProposalStatusByID: [String: GoatBotProposalStatus] = [:]
    public internal(set) var deferredProposalIDs: Set<String> = []
    public internal(set) var proposalErrors: [String: String] = [:]

    // MARK: Bot Home Files (listBotArtifacts)

    public internal(set) var botFilesPhase: HomePhase = .idle
    public internal(set) var botFiles: [GoatBotArtifactFile] = []
    public internal(set) var botFilesTruncated = false
    public internal(set) var botFilesSupported = true
    public internal(set) var botFilesError: String?
    public var botFilesFilter: GoatBotFilesFilter = .all
    public var botFilesSearchQuery = ""
    public internal(set) var presentedBotFilePreview: GoatBotPresentedFilePreview?

    // MARK: Unread Divider, New-Below Pill & Visit Mark-Read (S1-02)

    public internal(set) var unreadTracker = GoatBotUnreadTracker()
    public internal(set) var newBelowTracker = GoatBotNewBelowTracker()

    // MARK: Collapsible Steps & Bot Home Work Folding

    /// RN D3 (`GoatBotScreen.activity.test.tsx:222`) & Desktop (`BotChatCleanView.test.tsx`):
    /// main bot chat and member bot chat stay free of inline tool-call / steps rows.
    public var showsInlineActivitySteps = false
    public internal(set) var activityPlacement: GoatBotActivityPlacement = .empty
    public internal(set) var activityMarksStore = GoatBotActivityMarksStore()
    public internal(set) var homeWorkItems: [GoatBotHomeWorkItem] = []
    public internal(set) var showAllFinishedWork = false
    public internal(set) var showSnoozedWork = false
    public internal(set) var expandedWorkThreadIDs: [String] = []
    public internal(set) var expandedWorkActivityIDs: Set<String> = []

    public internal(set) var parity = GoatBotParityStore()
    // MARK: Live Voice v2 (S1-04)

    public internal(set) var liveVoicePresentation: GoatBotLiveVoicePresentation?
    public var liveVoiceClient: (any GoatCoreLiveVoiceProviding)?
    public var onPresentLiveVoice: (@MainActor (LiveVoiceV2Target) -> Void)?

    // MARK: Proactive briefing

    public internal(set) var briefing: GoatBotBriefing?
    public internal(set) var briefingBusy = false
    public internal(set) var briefingError: String?
    public var briefingShowsAllItems = false
    public internal(set) var expandedWhyKeys: Set<String> = []
    public internal(set) var snoozeOpenKey: String?

    // MARK: Home (routines, channels)

    public internal(set) var homePhase: HomePhase = .idle
    public internal(set) var machineLabel = ""
    public internal(set) var routines: [GoatBotRoutine] = []
    public internal(set) var channels: GoatBotChannelsState = .checking
    public internal(set) var routinesBusy: Set<String> = []
    public internal(set) var runsInFlight: Set<String> = []
    public internal(set) var routineErrors: [String: String] = [:]
    public internal(set) var runErrors: [String: String] = [:]
    public internal(set) var pendingRunConfirmation: GoatBotRunConfirmation?
    public var routinesShowAll = false
    public internal(set) var expandedRoutineIDs: Set<String> = []
    public internal(set) var openRunByRoutineID: [String: String] = [:]
    /// R16-10, R16-11: routine create, edit and delete (access, the check-in draft, delete confirmation and errors).
    public internal(set) var routineEdit = GoatBotRoutineEditState()
    /// Background tasks reported by the chat's page projection (`GoatBotPageProjection`).
    public internal(set) var snapshotActiveWork: [GoatBotActiveWorkItem] = []
    /// Live running child worker threads synced from `workspace.snapshot?.threads`.
    public internal(set) var workspaceActiveWork: [GoatBotActiveWorkItem] = []
    /// Raw thread IDs already known to be idle/completed/archived in `workspace.snapshot?.threads`.
    var settledWorkspaceThreadIDs: Set<String> = []
    /// Recent/active work threads shown in Bot Home Work section.
    public internal(set) var homeWorkThreads: [ThreadSummary] = []
    /// Workers that the threads in homeWorkThreads started. The status line counts the ones that wait for the person.
    var homeNestedThreads: [ThreadSummary] = []
    /// Chats closed on this phone since the roster was read, the last one first.
    var recentlyClosedChats: [GoatBotChat] = []
    public internal(set) var isReopeningChat = false
    /// Paired machines summary shown in Bot Home Computers section.
    public internal(set) var homeMachines: [MachineSummary] = []

    /// Bumped on every row mutation so `GoatBotChatView` can sync Find without diffing `[GoatBotChatRow]`.
    public internal(set) var rowsRevision = 0
    /// Pagination state from the latest snapshot.
    public internal(set) var hasMoreHistory = false
    public internal(set) var oldestSeq: UInt64?
    public internal(set) var isLoadingOlderHistory = false
    public internal(set) var olderHistoryError: String?
    var hasLoadedOlderPages = false
    public var hasOlderHistory: Bool { hasMoreHistory && oldestSeq != nil }
    public var nextBeforeSeq: UInt64? { oldestSeq }
    /// When `true` (production `GoatBotRouteScreen`), `open(bot:)` defers `reloadHome()` until the Home sheet opens.
    public var deferHomeLoad = false
    /// Set by `cancelAllTasks()` when the view disappears so returning triggers a catch-up refresh.
    var needsResumeRefresh = false

    // MARK: Internals

    @ObservationIgnored let taskBox = GoatBotViewModelTaskBox()
    /// Bumped on every bot or chat switch; async work started under an older value never writes.
    var generation = 0
    /// Bumped on every subscribe, so events from a replaced stream are dropped.
    var streamEpoch = 0
    var resyncCount = 0
    var homeGeneration = 0
    var heldUTF16: [String: Int] = [:]
    var rowIndexByID: [String: Int] = [:]
    var feedIndexByRowID: [String: Int] = [:]
    var chatListIndexByRowID: [String: Int] = [:]
    var startTask: Task<Void, Never>? { didSet { taskBox.set("start", startTask) } }
    var loadTask: Task<Void, Never>? { didSet { taskBox.set("load", loadTask) } }
    var streamTask: Task<Void, Never>? { didSet { taskBox.set("stream", streamTask) } }
    var homeTask: Task<Void, Never>? { didSet { taskBox.set("home", homeTask) } }
    var syncObserverTask: Task<Void, Never>? { didSet { taskBox.set("syncObserver", syncObserverTask) } }
    var syncTimeoutTask: Task<Void, Never>? { didSet { taskBox.set("syncTimeout", syncTimeoutTask) } }
    var visitTask: Task<Void, Never>? { didSet { taskBox.set("visit", visitTask) } }
    var isScreenFocused = false
    var isScreenReading = false
    var serverLastVisitedAt: Date?
    var serverReportedUnreadAtOpen = false
    var lastPersistedVisitKey: String?
    var isUnreadDividerCurrentlyVisible = false
    var lastRenderedUnreadDividerRowID: String?
    var lastRenderedUnreadCount = 0
    var locallyResolvedQuestionIDs: Set<String> = []
    var awaitingSync = false
    var rosterSyncRetryInFlight = false
    var syncRetryTimeoutNanoseconds: UInt64 = 12_000_000_000
    var nextClientKey = 0
    var sentAttachmentsByKey: [String: [ComposerAttachmentItem]] = [:]
    var optimisticBaselineUserCountByKey: [String: Int] = [:]
    let attachmentStagingDirectory: URL
    let localReadStore: GoatBotLocalReadStore

    deinit {
        taskBox.cancelAll()
    }

    public let service: any GoatBotFullServicing
    public let clock: GoatBotClock
    public var navigation: GoatBotFullNavigation
    let now: @Sendable () -> Date

    public init(
        service: any GoatBotFullServicing,
        clock: GoatBotClock = GoatBotClock(),
        navigation: GoatBotFullNavigation = GoatBotFullNavigation(),
        now: @escaping @Sendable () -> Date = { Date() },
        attachmentStagingDirectory: URL = FileManager.default.temporaryDirectory
            .appendingPathComponent("goat-bot-attachments", isDirectory: true),
        localReadStore: GoatBotLocalReadStore = .shared
    ) {
        self.attachmentStagingDirectory = attachmentStagingDirectory
        self.localReadStore = localReadStore
        self.service = service
        self.clock = clock
        self.navigation = navigation
        self.now = now
    }

    public var currentDate: Date { now() }

    /// What the composer's @ can mention (machines and threads), set by the route from the workspace.
    public var triggerSources: GoatBotTriggerSources?
    /// The trigger whose menu the person closed ("kind:start"), until the text moves to another trigger.
    var dismissedTriggerKey: String?
    /// The text length when the menu was closed; shorter text reopens it (RN minLength).
    var dismissedTriggerMinLength = 0
    /// The bot the route asked for (RN `botId`); nil opens the main bot, the first listed.
    public var requestedBotID: String?
    /// The machine id the roster named for that bot (RN `rosterEnvironmentId`). It is matched by id only: machines can
    /// share or change names (useMobileBotRoster.ts:534,555-577).
    public var requestedMachineID: String?

    /// P6G3-05: the route named a bot the loaded list does not have (RN "This bot isn't available.").
    public var botUnavailable: Bool {
        guard let requestedBotID, bot == nil, loadPhase == .loaded, !awaitingSync else { return false }
        // The named machine decides: the same id on another machine is a different bot.
        return !bots.contains { isRequested($0, id: requestedBotID) }
    }

    /// P6G3-03, P8A1-08: the header, chat tabs and composer belong to an open bot. While the roster loads, when it lists
    /// no bot, and for the roster retry and the unavailable notice, the screen shows no chrome
    /// (GoatBotRouteScreen.tsx:266-286).
    public var showsChatChrome: Bool { bot != nil && !showsRosterRetry && !botUnavailable }

    /// The bot list could not be read, so no bot is open: RN's syncing line with Try again.
    public var showsRosterRetry: Bool {
        if case .failed = loadPhase, bot == nil { return true }
        return false
    }

    // MARK: - Loading and switching

    /// Lists the bots and opens the first one. Runs once.
    public func start() async {
        await start(allowAlreadyLoading: false)
    }

    private func start(allowAlreadyLoading: Bool) async {
        guard loadPhase == .idle || (allowAlreadyLoading && loadPhase == .loading) else { return }
        loadPhase = .loading
        let seededBot = bot
        let seededBotID = seededBot?.id
        let seededMachineID = seededBot?.machineID
        let seededChatID = chatID
        let canSpeculativeLoad: Bool = {
            guard let seededBot, seededChatID != nil else { return false }
            if service is ClientGoatBotFullService {
                return HostScopedThreadID.parse(canonicalServiceBotID(for: seededBot)) != nil
            }
            return true
        }()
        if canSpeculativeLoad {
            let captured = generation
            loadTask?.cancel()
            loadTask = Task { [weak self] in await self?.loadChat(generation: captured) }
        }
        do {
            let listed = try await service.listBots()
            guard !Task.isCancelled else {
                if rows.isEmpty && loadPhase == .loading { loadPhase = .idle }
                return
            }
            bots = listed
            let target = selectTargetBot(from: listed)
            guard let first = target else {
                let syncing = await service.isRosterSyncing(machineID: requestedMachineID)
                guard !Task.isCancelled else {
                    if rows.isEmpty && loadPhase == .loading { loadPhase = .idle }
                    return
                }
                bot = nil
                chats = []
                chatID = nil
                loadTask?.cancel()
                streamTask?.cancel()
                if syncing {
                    awaitingSync = true
                    loadPhase = .loading
                    armSyncRecovery(boundedWait: true)
                    return
                }
                awaitingSync = false
                loadPhase = .loaded
                if service is ClientGoatBotFullService {
                    armSyncRecovery(boundedWait: false)
                }
                return
            }
            clearSyncRecovery()
            // If seeded bot and primary chat already match, reconcile metadata in place without clearing rows or double-loading.
            if let seededBotID, let seededChatID,
               matchesSeededBot(first, seededBotID: seededBotID, seededMachineID: seededMachineID),
               first.chats.first?.id == seededChatID {
                bot = first
                chats = first.chats
                if activeModelState == nil {
                    activeModelState = first.modelState
                }
                machineLabel = first.machineName
                if !deferHomeLoad && homePhase == .idle {
                    reloadHome()
                }
                return
            }
            open(bot: first)
        } catch {
            if error is CancellationError || Task.isCancelled {
                if rows.isEmpty && loadPhase == .loading {
                    loadPhase = .idle
                }
                return
            }
            if seededBotID == nil || rows.isEmpty {
                loadPhase = .failed(Self.message(for: error))
            } else {
                banner = Self.message(for: error)
            }
        }
    }

    /// Opens a bot's main chat and its Home (the roster's entry point).
    public func open(botID: String) {
        guard let target = bots.first(where: { $0.id == botID }) else { return }
        open(bot: target)
    }

    /// Opens this bot (two machines can list the same id; the roster's machine picks between them).
    func open(bot target: GoatBotFullBot) {
        bot = target
        chats = target.chats
        activeModelState = target.modelState
        isModelPickerPresented = false
        homeGeneration += 1
        machineLabel = target.machineName
        routines = []
        channels = .checking
        homePhase = .idle
        routineErrors = [:]
        runErrors = [:]
        routinesBusy = []
        runsInFlight = []
        pendingRunConfirmation = nil
        openRunByRoutineID = [:]
        expandedRoutineIDs = []
        routinesShowAll = false
        routineEdit = GoatBotRoutineEditState()
        showAllFinishedWork = false
        showSnoozedWork = false
        expandedWorkThreadIDs = []
        expandedWorkActivityIDs = []
        botFilesPhase = .idle
        botFiles = []
        botFilesTruncated = false
        botFilesSupported = true
        botFilesError = nil
        botFilesFilter = .all
        botFilesSearchQuery = ""
        presentedBotFilePreview = nil
        recentlyClosedChats = []
        switchChat(to: target.chats.first?.id, clearRows: true)
        if !deferHomeLoad {
            reloadHome()
        }
    }

    /// RN MobileBotChatSwitcher tab select.
    public func selectChat(_ id: String) {
        guard id != chatID, chats.contains(where: { $0.id == id }) else { return }
        switchChat(to: id, clearRows: true)
    }

    func switchChat(to id: String?, clearRows: Bool) {
        generation += 1
        loadTask?.cancel()
        streamTask?.cancel()
        loadTask = nil
        streamTask = nil
        chatID = id
        if clearRows {
            replaceRows([])
        }
        hasMoreHistory = false
        oldestSeq = nil
        isLoadingOlderHistory = false
        olderHistoryError = nil
        hasLoadedOlderPages = false
        approvals = []
        approvalsInFlight = []
        closedApprovalIDs = []
        approvalErrors = [:]
        questions = []
        questionDrafts = [:]
        questionsInFlight = []
        closedQuestionIDs = []
        questionErrors = [:]
        locallyResolvedQuestionIDs = []
        proposals = []
        canResolveProposals = true
        proposalsInFlight = []
        settledProposalStatusByID = [:]
        deferredProposalIDs = []
        proposalErrors = [:]
        activityPlacement = .empty
        parity.resetForChatSwitch()
        liveVoicePresentation = nil
        resetUnreadStateForChatSwitch()
        liveStatus = nil
        turnRunning = false
        stopPending = false
        snapshotActiveWork = []
        banner = nil
        briefing = nil
        briefingError = nil
        briefingBusy = false
        expandedWhyKeys = []
        snoozeOpenKey = nil
        briefingShowsAllItems = false
        pendingCloseChatID = nil
        // RN drops the draft when the chat changes (useGoatBotDraftOwner.ts:40-66); staged copies go with it.
        composerText = ""
        takeDictatedDraft()
        discardStagedAttachments()
        sentAttachmentsByKey = [:]
        optimisticBaselineUserCountByKey = [:]
        attachmentAlert = nil
        alert = nil
        pendingMemoryReset = false
        isModelPickerPresented = false
        resetModelSwitchStateForChatSwitch()
        guard id != nil else {
            loadPhase = .loaded
            return
        }
        loadPhase = .loading
        let captured = generation
        loadTask = Task { [weak self] in await self?.loadChat(generation: captured) }
    }

    /// Retries after a failed first load or a banner. With no bot open the first bot list failed, so the retry lists
    /// the bots again (RN Try again re-runs the roster or ensure step, GoatBotRouteScreen.tsx:266-283,
    /// GoatBotScreen.tsx:1113); reloading a chat there would wait for a bot that never arrives.
    public func retry() {
        banner = nil
        guard bot != nil else {
            clearSyncRecovery()
            startTask?.cancel()
            loadTask?.cancel()
            // Keep `.loading` visible across `refreshWorkspace()` so the feed shows a spinner
            // instead of a blank screen and never sticks at `.idle` if cancelled mid-refresh.
            loadPhase = .loading
            let refreshWorkspace = onRetryWorkspaceRefresh
            startTask = Task { [weak self] in
                if let refreshWorkspace {
                    await refreshWorkspace()
                }
                guard let self else { return }
                guard !Task.isCancelled else {
                    if self.bot == nil && self.rows.isEmpty && self.loadPhase == .loading {
                        self.loadPhase = .failed(GoatBotChatCopy.rosterSyncing)
                    }
                    return
                }
                await self.start(allowAlreadyLoading: true)
            }
            return
        }
        let captured = generation
        streamTask?.cancel()
        loadTask?.cancel()
        if rows.isEmpty { loadPhase = .loading }
        loadTask = Task { [weak self] in await self?.loadChat(generation: captured) }
    }

    public func dismissBanner() { banner = nil }

    func loadChat(generation captured: Int) async {
        guard let bot, let chatID else { return }
        let serviceBotID = canonicalServiceBotID(for: bot)
        let startedModelSwitchSeq = currentModelSwitchSeq
        do {
            let snapshot = try await service.loadChat(botID: serviceBotID, chatID: chatID)
            guard captured == generation, !Task.isCancelled else { return }
            apply(snapshot: snapshot, startedModelSwitchSeq: startedModelSwitchSeq)
            loadPhase = .loaded
            syncUnreadStateAfterRowChange(
                snapshotLastVisitedAt: snapshot.lastVisitedAt,
                snapshotHasUnread: snapshot.hasUnreadAtOpen
            )
            subscribe(generation: captured)
        } catch {
            guard captured == generation, !(error is CancellationError), !Task.isCancelled else { return }
            if rows.isEmpty && loadPhase != .loaded {
                loadPhase = .failed(Self.message(for: error))
            } else {
                banner = Self.message(for: error)
            }
        }
    }

    func apply(snapshot: GoatBotChatSnapshot, startedModelSwitchSeq: UInt64? = nil) {
        let mergedRows = Self.reconcileSnapshotRows(
            existing: rows,
            incoming: snapshot.rows,
            hasMoreHistory: snapshot.hasMoreHistory,
            turnRunning: snapshot.turnRunning,
            hasLoadedOlderPages: hasLoadedOlderPages,
            baselineCounts: optimisticBaselineUserCountByKey
        )
        replaceRows(mergedRows)
        if let snapModel = snapshot.modelState,
           !shouldIgnoreSnapshotModelState(snapModel, startedModelSwitchSeq: startedModelSwitchSeq),
           activeModelState != snapModel {
            activeModelState = snapModel
            recordAcceptedSnapshotModelState()
        }
        let incomingIDs = Set(snapshot.rows.map(\.id))
        let preservedEarlierRows = mergedRows.contains { row in
            row.id != "streaming-tail"
                && !(row.kind == .user && row.id.hasPrefix("local-"))
                && !incomingIDs.contains(row.id)
        }
        if (hasLoadedOlderPages || preservedEarlierRows), !snapshot.rows.isEmpty {
            if let currentOldest = oldestSeq, let snapOldest = snapshot.oldestSeq {
                let nextOldest = min(currentOldest, snapOldest)
                if oldestSeq != nextOldest { oldestSeq = nextOldest }
            } else if oldestSeq == nil && hasMoreHistory && oldestSeq != snapshot.oldestSeq {
                oldestSeq = snapshot.oldestSeq
            }
        } else if !(mergedRows.count > 0 && snapshot.rows.isEmpty && (snapshot.hasMoreHistory || snapshot.turnRunning)) {
            if hasMoreHistory != snapshot.hasMoreHistory { hasMoreHistory = snapshot.hasMoreHistory }
            if oldestSeq != snapshot.oldestSeq { oldestSeq = snapshot.oldestSeq }
        }
        if olderHistoryError != nil { olderHistoryError = nil }
        if approvals != snapshot.approvals { approvals = snapshot.approvals }
        let nextInFlight = approvalsInFlight.filter { id in snapshot.approvals.contains { $0.requestID == id } }
        if approvalsInFlight != nextInFlight { approvalsInFlight = nextInFlight }
        let nextClosed = closedApprovalIDs.filter { id in snapshot.approvals.contains { $0.requestID == id } }
        if closedApprovalIDs != nextClosed { closedApprovalIDs = nextClosed }
        let nextErrors = approvalErrors.filter { id, _ in snapshot.approvals.contains { $0.requestID == id } }
        if approvalErrors != nextErrors { approvalErrors = nextErrors }
        applyQuestions(snapshot.questions)
        if canResolveProposals != snapshot.canResolveProposals {
            canResolveProposals = snapshot.canResolveProposals
        }
        applyProposals(snapshot.proposals)
        if activityPlacement != snapshot.activityPlacement {
            activityPlacement = snapshot.activityPlacement
        }
        if liveStatus != snapshot.liveStatus { liveStatus = snapshot.liveStatus }
        if turnRunning != snapshot.turnRunning { turnRunning = snapshot.turnRunning }
        syncRunningProviderState(turnRunning: snapshot.turnRunning, snapshotProviderInstanceID: snapshot.activeTurnProviderInstanceID)
        if !snapshot.turnRunning, stopPending { stopPending = false }
        if snapshotActiveWork != snapshot.activeWork { snapshotActiveWork = snapshot.activeWork }
        let nextBriefing = (bot?.isMain == true && chatID == chats.first?.id) ? snapshot.briefing : nil
        if briefing != nextBriefing { briefing = nextBriefing }
        if loadPhase == .loaded {
            syncUnreadStateAfterRowChange(
                snapshotLastVisitedAt: snapshot.lastVisitedAt,
                snapshotHasUnread: snapshot.hasUnreadAtOpen
            )
        }
    }
}

