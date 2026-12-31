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
    /// The replies with the ellipsis under them. Every reply on screen reads this, so it is only written when it changes.
    var replyFooters = GoatBotReplyFooters()
    /// Only replies containing cards need a segmented presentation during streaming.
    var cardReplies: [String: [GoatBotReplyPart]] = [:]
    /// Ordinary replies use the existing block cache once streaming finishes.
    public internal(set) var markdownByRowID: [String: [MarkdownBlock]] = [:]
    /// A recoverable failure while rows stay on screen.
    public internal(set) var banner: String?
    public internal(set) var liveStatus: GoatBotLivePhase?
    public internal(set) var turnRunning = false {
        didSet {
            if oldValue, !turnRunning { face.turnEndedAt = Date() }
            if turnRunning, lastRunEnd != nil { lastRunEnd = nil }
        }
    }
    /// Nil until the computer says how the turn ended, which can be after the turn is over here.
    var lastRunEnd: GoatBotRunEnd?
    @ObservationIgnored let face = GoatBotChatFace()
    public internal(set) var stopPending = false
    public var composerText = "" {
        didSet {
            syncDismissedTrigger()
            if composerText != oldValue { saveDraft() }
        }
    }
    /// The message the next one quotes. It is part of the draft.
    public internal(set) var composerQuote: GoatQuotedMessage? {
        didSet { if composerQuote != oldValue { saveDraft() } }
    }
    let quoteReveal = GoatQuoteReveal()
    /// The full-screen viewer a tap on a staged attachment opens.
    let attachmentPreview = ComposerAttachmentPreviewModel()
    @ObservationIgnored let draftState = GoatBotDraftState()
    public internal(set) var presentedArtifact: GoatBotArtifactRef?
    public internal(set) var pendingCloseChatID: String?
    /// The files of unsent messages. The route hands over the app's store, which outlives the screen.
    @ObservationIgnored var unsentFiles = GoatBotUnsentFiles()
    /// The chat that was open in each earlier generation.
    @ObservationIgnored var attachmentHomes: [Int: GoatBotAttachmentHome] = [:]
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
    let requestState = GoatBotPersonRequestState()
    var queuedEdit: GoatBotQueuedEdit?
    /// The messages on screen are the phone's own copy; the computer has not answered yet.
    var isShowingSavedMessages = false
    @ObservationIgnored var composerMentions = ComposerMentionText()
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
    /// Long replies and proposals the reader opened, by row and proposal ID. A row that changes stacks is made anew and has to know.
    var openedDetailIDs: Set<String> = []
    /// Replies whose row got another ID with the last page.
    @ObservationIgnored var savedReplyIDs: [String: String] = [:]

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
    let artifactStates = GoatBotArtifactStates()
    // MARK: Live Voice v2 (S1-04)

    public internal(set) var liveVoicePresentation: GoatBotLiveVoicePresentation?
    public var liveVoiceClient: (any GoatCoreLiveVoiceProviding)?
    /// Demo Mode has no computer, no voice provider and no models. Calls, dictation and the model picker are not offered then.
    var isDemo = false
    public var onPresentLiveVoice: (@MainActor (LiveVoiceV2Target) -> Void)?

    // MARK: Proactive briefing

    public internal(set) var briefing: GoatBotBriefing?
    let hiddenBriefingItems: GoatBriefingHiddenItems
    /// Marked read by opening one of its items. It stays, so the other items can still be opened.
    @ObservationIgnored var openedBriefing: GoatBotBriefing?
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
    struct ChatTitle {
        let text: String
        let sequence: UInt64
        enum Origin { case pendingRename, person, other }
        let origin: Origin
    }
    var chatCardTitles: [String: ChatTitle] = [:]

    func withCardTitle(_ chat: GoatBotChat) -> GoatBotChat {
        guard let name = chatCardTitles[chat.id], name.text != chat.title else { return chat }
        return GoatBotChat(id: chat.id, title: name.text)
    }

    public internal(set) var isReopeningChat = false
    /// Paired machines summary shown in Bot Home Computers section.
    public internal(set) var homeMachines: [MachineSummary] = []

    /// Bumped on every row mutation so `GoatBotChatView` can sync Find without diffing `[GoatBotChatRow]`.
    public internal(set) var rowsRevision = 0
    /// Pagination state from the latest snapshot.
    public internal(set) var hasMoreHistory = false
    public internal(set) var oldestSeq: UInt64?
    /// The last line of the log that the messages on screen reach without a hole.
    var newestSeq: UInt64?
    /// The newest read on screen (`GoatBotChatSnapshot.readOrder`).
    @ObservationIgnored var shownReadOrder: UInt64 = 0
    /// The chat opened before the list of bots came, so its name and tabs are only what the link knew.
    var isRosterMissing = false
    public internal(set) var isLoadingOlderHistory = false
    public internal(set) var olderHistoryError: String?
    var hasLoadedOlderPages = false
    /// Not while only the saved messages show: the computer has not answered, so it cannot be asked for more.
    public var hasOlderHistory: Bool { hasMoreHistory && oldestSeq != nil && !isShowingSavedMessages }
    public var nextBeforeSeq: UInt64? { oldestSeq }
    /// When `true` (production `GoatBotRouteScreen`), `open(bot:)` defers `reloadHome()` until the Home sheet opens.
    public var deferHomeLoad = false
    /// Set by `cancelAllTasks()` when the view disappears so returning triggers a catch-up refresh.
    var needsResumeRefresh = false
    @ObservationIgnored var wasInBackground = false

    // MARK: Internals

    @ObservationIgnored let taskBox = GoatBotViewModelTaskBox()
    /// Bumped on every bot or chat switch; async work started under an older value never writes.
    var generation = 0
    /// Computer and bot of every new chat that is being opened. Two computers can list the same bot ID.
    @ObservationIgnored var openingChats: Set<[String?]> = []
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
    @ObservationIgnored var connectionTask: Task<Void, Never>? { didSet { taskBox.set("connection", connectionTask) } }
    /// The connection the chat's pictures are read on. It stays while the computer is away, so a new value means a new connection.
    public internal(set) var attachmentConnection: String?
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
    /// Loads the chat again after a load or its live stream failed.
    @ObservationIgnored let recovery = GoatBotChatRecovery()
    @ObservationIgnored let chatSurface = GoatBotChatSurface()
    /// The route hands over the app's own outbox; any other model keeps its messages to itself.
    @ObservationIgnored var outbox: GoatBotOutbox
    @ObservationIgnored var outboxObservation: GoatBotOutboxObservation?
    /// Settings > Composer: what a message does while a turn runs.
    @ObservationIgnored var followUpPreference: @MainActor () -> FollowUpBehavior = { SettingsPreferences.app.document.resolvedFollowUpBehavior }
    var sentAttachmentsByKey: [String: [ComposerAttachmentItem]] = [:]
    var optimisticBaselineUserCountByKey: [String: Int] = [:]
    /// The newest line of the log on screen when a message was sent.
    var optimisticNewestSeqByKey: [String: UInt64] = [:]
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
        localReadStore: GoatBotLocalReadStore = .shared,
        briefingHiddenItems: GoatBriefingHiddenItems = GoatBriefingHiddenItems()
    ) {
        outbox = GoatBotOutbox()
        self.attachmentStagingDirectory = attachmentStagingDirectory
        self.localReadStore = localReadStore
        self.hiddenBriefingItems = briefingHiddenItems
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

    /// P6G3-05: the route named a bot, or a machine, the loaded list does not have (RN "This bot isn't available.").
    public var botUnavailable: Bool {
        guard requestedBotID != nil || requestedMachineID != nil, bot == nil, loadPhase == .loaded, !awaitingSync else { return false }
        // The named machine decides: the same id on another machine is a different bot.
        return selectTargetBot(from: bots) == nil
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

    func start(allowAlreadyLoading: Bool) async {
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
        let changes = GoatBotWorkspaceChanges()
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
                if syncing, canSpeculativeLoad {
                    // The chat is open and loads by itself. Only the list of bots is not there yet.
                    bots = seededBot.map { [$0] } ?? listed
                    return followRoster(changes)
                }
                rememberAttachmentHome()
                bot = nil
                chats = []
                chatID = nil
                claimSurface()
                loadTask?.cancel()
                streamTask?.cancel()
                if syncing {
                    awaitingSync = true
                    loadPhase = .loading
                    armSyncRecovery(boundedWait: true, changes: changes)
                    return
                }
                awaitingSync = false
                loadPhase = .loaded
                if service is ClientGoatBotFullService {
                    armSyncRecovery(boundedWait: false, changes: changes)
                }
                return
            }
            clearSyncRecovery()
            isRosterMissing = false
            // If seeded bot and primary chat already match, reconcile metadata in place without clearing rows or double-loading.
            if let seededBotID, let seededChatID,
               matchesSeededBot(first, seededBotID: seededBotID, seededMachineID: seededMachineID),
               first.chats.first?.id == seededChatID {
                bot = first
                chats = first.chats.map { withCardTitle($0) }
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
            if canSpeculativeLoad {
                // The open chat says itself when it cannot be loaded.
                if GoatBotRefusal.isRefusal(error) { GoatCoreLog.warning("A computer refused the list of bots: \(error.localizedDescription)") }
                followRoster(changes)
            } else {
                loadPhase = .failed(Self.message(for: error))
                armSyncRecovery(boundedWait: false, changes: changes)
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
        rememberAttachmentHome()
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
        chatCardTitles = [:]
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
        rememberAttachmentHome()
        generation += 1
        recovery.reset()
        loadTask?.cancel()
        streamTask?.cancel()
        loadTask = nil
        streamTask = nil
        chatID = id
        claimSurface()
        if clearRows {
            replaceRows([])
        }
        hasMoreHistory = false
        oldestSeq = nil
        newestSeq = nil
        isLoadingOlderHistory = false
        olderHistoryError = nil
        hasLoadedOlderPages = false
        approvals = []
        approvalsInFlight = []
        closedApprovalIDs = []
        approvalErrors = [:]
        requestState.reset()
        queuedEdit = nil
        isShowingSavedMessages = false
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
        openedDetailIDs = []
        proposalErrors = [:]
        activityPlacement = .empty
        parity.resetForChatSwitch()
        liveVoicePresentation = nil
        resetUnreadStateForChatSwitch()
        liveStatus = nil
        turnRunning = false
        lastRunEnd = nil
        face.turnEndedAt = nil
        stopPending = false
        snapshotActiveWork = []
        banner = nil
        briefing = nil
        openedBriefing = nil
        briefingError = nil
        briefingBusy = false
        expandedWhyKeys = []
        snoozeOpenKey = nil
        briefingShowsAllItems = false
        pendingCloseChatID = nil
        // Every chat has its own words, and its own files (GoatBotUnsentFiles).
        showStoredDraft()
        quoteReveal.reset()
        takeDictatedDraft()
        sentAttachmentsByKey = [:]
        optimisticBaselineUserCountByKey = [:]
        optimisticNewestSeqByKey = [:]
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
}

/// A reply that was written here can come back from the computer under another ID.
extension GoatBotFullViewModel {
    /// The new IDs of the replies that `next` has under another one.
    static func savedReplies(from previous: [GoatBotChatRow], to next: [GoatBotChatRow]) -> [String: String] {
        let ids = Set(next.map(\.id)), old = Set(previous.map(\.id))
        let gone = previous.suffix(8).filter { $0.kind == .bot && !$0.text.isEmpty && !ids.contains($0.id) }
        guard !gone.isEmpty else { return [:] }
        var arrived = next.filter { $0.kind == .bot && !$0.isStreaming && !old.contains($0.id) }
        var saved: [String: String] = [:]
        for row in gone {
            let words = row.text.trimmingCharacters(in: .whitespacesAndNewlines)
            // The last pieces of a reply that is still written can come only with its saved form.
            guard let index = arrived.firstIndex(where: {
                let text = $0.text.trimmingCharacters(in: .whitespacesAndNewlines)
                return row.isStreaming ? text.hasPrefix(words) : text == words
            }) else { continue }
            saved[row.id] = arrived.remove(at: index).id
        }
        return saved
    }

    /// What the reader opened stays open under the new ID.
    func noteSavedReplies(from previous: [GoatBotChatRow], to next: [GoatBotChatRow]) {
        savedReplyIDs = Self.savedReplies(from: previous, to: next)
        for (old, new) in savedReplyIDs where openedDetailIDs.contains(old) {
            openedDetailIDs.insert(new)
            openedDetailIDs.remove(old)
        }
    }
}
