import Foundation
import Observation

/// Navigation the GOAT Bot screens hand to their host (artifact viewer, thread, URL, bot Home, Settings › Channels).
public struct GoatBotFullNavigation {
    var fileOpener: @MainActor (GoatThreadRef) -> (@MainActor @Sendable (String, Int?) -> Void)? = { _ in nil }
    public var openArtifact: @MainActor (GoatBotArtifactRef) -> Void
    public var openThread: @MainActor (String) -> Void
    public var openURL: @MainActor (URL) -> Void
    public var openHome: @MainActor () -> Void
    public var openChannels: @MainActor () -> Void
    /// Whether Settings › Channels can open; the Home sheet's Channels action shows only then (P7T1a-05).
    public var channelsAvailable: @MainActor () -> Bool
    /// R16-15: closes Home and pushes Settings › Scheduled tasks over the chat, so Back returns to the bot
    /// (GoatBotScreen.tsx:709-720,1042-1049).
    public var openScheduledTasks: @MainActor () -> Void
    /// Whether Settings › Scheduled tasks can open. A routine's Edit shows only then.
    public var scheduledTasksAvailable: @MainActor () -> Bool

    public init(
        openArtifact: @escaping @MainActor (GoatBotArtifactRef) -> Void = { _ in },
        openThread: @escaping @MainActor (String) -> Void = { _ in },
        openURL: @escaping @MainActor (URL) -> Void = { _ in },
        openHome: @escaping @MainActor () -> Void = {},
        openChannels: @escaping @MainActor () -> Void = {},
        channelsAvailable: @escaping @MainActor () -> Bool = { true },
        openScheduledTasks: @escaping @MainActor () -> Void = {},
        scheduledTasksAvailable: @escaping @MainActor () -> Bool = { false }
    ) {
        self.openArtifact = openArtifact
        self.openThread = openThread
        self.openURL = openURL
        self.openHome = openHome
        self.openChannels = openChannels
        self.channelsAvailable = channelsAvailable
        self.openScheduledTasks = openScheduledTasks
        self.scheduledTasksAvailable = scheduledTasksAvailable
    }
}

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

    // MARK: Approvals

    public internal(set) var approvals: [GoatBotApproval] = []
    public internal(set) var approvalsInFlight: Set<String> = []
    public internal(set) var closedApprovalIDs: Set<String> = []
    public internal(set) var approvalErrors: [String: String] = [:]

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

    // MARK: Internals

    /// Bumped on every bot or chat switch; async work started under an older value never writes.
    var generation = 0
    /// Bumped on every subscribe, so events from a replaced stream are dropped.
    var streamEpoch = 0
    var resyncCount = 0
    var homeGeneration = 0
    var heldUTF16: [String: Int] = [:]
    var rowIndexByID: [String: Int] = [:]
    var feedIndexByRowID: [String: Int] = [:]
    var loadTask: Task<Void, Never>?
    var streamTask: Task<Void, Never>?
    var homeTask: Task<Void, Never>?
    var nextClientKey = 0
    var sentAttachmentsByKey: [String: [ComposerAttachmentItem]] = [:]
    let attachmentStagingDirectory: URL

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
            .appendingPathComponent("goat-bot-attachments", isDirectory: true)
    ) {
        self.attachmentStagingDirectory = attachmentStagingDirectory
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
        guard let requestedBotID, bot == nil, loadPhase == .loaded else { return false }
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
        guard loadPhase == .idle else { return }
        loadPhase = .loading
        do {
            let listed = try await service.listBots()
            bots = listed
            // A named bot never falls back to another one (GoatBotRouteScreen.tsx:266-274).
            let target = requestedBotID.map { id in
                listed.first { isRequested($0, id: id) }
            } ?? listed.first
            guard let first = target else {
                loadPhase = .loaded
                return
            }
            open(bot: first)
        } catch {
            loadPhase = .failed(Self.message(for: error))
        }
    }

    /// Opens a bot's main chat and its Home (the roster's entry point).
    public func open(botID: String) {
        guard let target = bots.first(where: { $0.id == botID }) else { return }
        open(bot: target)
    }

    /// The named bot on the named machine; a bot whose machine is unknown never stands in for a named machine.
    private func isRequested(_ candidate: GoatBotFullBot, id: String) -> Bool {
        guard requestedMachineID == nil || candidate.machineID == requestedMachineID else { return false }
        if candidate.id == id { return true }
        guard let machine = requestedMachineID,
              let scoped = HostScopedThreadID.parse(candidate.id), scoped.environmentID == machine else { return false }
        return scoped.threadID == id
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
        switchChat(to: target.chats.first?.id, clearRows: true)
        reloadHome()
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
        approvals = []
        approvalsInFlight = []
        closedApprovalIDs = []
        approvalErrors = [:]
        liveStatus = nil
        turnRunning = false
        stopPending = false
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
        discardStagedAttachments()
        sentAttachmentsByKey = [:]
        attachmentAlert = nil
        alert = nil
        pendingMemoryReset = false
        isModelPickerPresented = false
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
            loadTask?.cancel()
            loadPhase = .idle
            loadTask = Task { [weak self] in await self?.start() }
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
        do {
            let snapshot = try await service.loadChat(botID: bot.id, chatID: chatID)
            guard captured == generation, !Task.isCancelled else { return }
            apply(snapshot: snapshot)
            loadPhase = .loaded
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

    func apply(snapshot: GoatBotChatSnapshot) {
        let reconciled = Self.reconcileOptimisticRows(existing: rows, incoming: snapshot.rows)
        replaceRows(reconciled)
        approvals = snapshot.approvals
        approvalsInFlight = approvalsInFlight.filter { id in snapshot.approvals.contains { $0.requestID == id } }
        closedApprovalIDs = closedApprovalIDs.filter { id in snapshot.approvals.contains { $0.requestID == id } }
        liveStatus = snapshot.liveStatus
        turnRunning = snapshot.turnRunning
        if !snapshot.turnRunning { stopPending = false }
        briefing = (bot?.isMain == true && chatID == chats.first?.id) ? snapshot.briefing : nil
    }

    func subscribe(generation captured: Int) {
        guard let bot, let chatID else { return }
        streamTask?.cancel()
        streamEpoch += 1
        let epoch = streamEpoch
        let stream = service.chatEvents(botID: bot.id, chatID: chatID)
        streamTask = Task { [weak self] in
            do {
                for try await event in stream {
                    guard let self, captured == self.generation, epoch == self.streamEpoch, !Task.isCancelled else { return }
                    self.apply(event)
                }
            } catch {
                guard let self, captured == self.generation, epoch == self.streamEpoch,
                      !(error is CancellationError), !Task.isCancelled else { return }
                self.banner = Self.message(for: error)
            }
        }
    }

    /// A feed operation that does not fit what is held: drop the stream, reload the chat, subscribe again.
    func resync() {
        resyncCount += 1
        streamEpoch += 1
        streamTask?.cancel()
        streamTask = nil
        let captured = generation
        loadTask?.cancel()
        loadTask = Task { [weak self] in await self?.loadChat(generation: captured) }
    }

    // MARK: - Feed operations

    /// Applies one host feed operation (goatBotNativeRowMapper.ts:538-548 / feed reducer exact-end rule).
    func apply(_ event: GoatBotStreamEvent) {
        switch event {
        case .snapshot(let snapshot): apply(snapshot: snapshot)
        case .insertRow(let row):
            if rowIndexByID[row.id] != nil {
                resync()
                return
            }
            var next = rows
            next.append(row)
            replaceRows(next)
        case .appendText(let rowID, let offset, let text):
            guard let index = rowIndexByID[rowID], heldUTF16[rowID] == offset else {
                resync()
                return
            }
            rows[index].text += text
            heldUTF16[rowID, default: 0] += text.utf16.count
            parseMarkdown(rows[index])
            refreshFeedRow(at: index)
        case .replaceText(let rowID, let text):
            guard let index = rowIndexByID[rowID] else {
                resync()
                return
            }
            rows[index].text = text
            heldUTF16[rowID] = text.utf16.count
            parseMarkdown(rows[index])
            refreshFeedRow(at: index)
        case .finishRow(let rowID):
            guard let index = rowIndexByID[rowID] else {
                resync()
                return
            }
            rows[index].isStreaming = false
            parseMarkdown(rows[index])
            refreshFeedRow(at: index)
        case .removeRow(let rowID):
            guard rowIndexByID[rowID] != nil else {
                resync()
                return
            }
            replaceRows(rows.filter { $0.id != rowID })
        case .delivery(let rowID, let delivery):
            guard let index = rowIndexByID[rowID] else {
                resync()
                return
            }
            rows[index].delivery = delivery
            refreshFeedRow(at: index)
        case .approvals(let list):
            approvals = list
            let open = Set(list.map(\.requestID))
            // Success held the lock until the projection removed the approval (ChildThreadApprovals.tsx:85).
            approvalsInFlight = approvalsInFlight.intersection(open)
            closedApprovalIDs = closedApprovalIDs.intersection(open)
            approvalErrors = approvalErrors.filter { open.contains($0.key) }
        case .liveStatus(let phase):
            liveStatus = phase
        case .turnRunning(let running):
            turnRunning = running
            if !running { stopPending = false }
        }
    }

    func replaceRows(_ next: [GoatBotChatRow]) {
        let previous = rows
        let previousIndices = rowIndexByID
        rows = next
        rowIndexByID = Dictionary(uniqueKeysWithValues: next.enumerated().map { ($1.id, $0) })
        heldUTF16 = Dictionary(uniqueKeysWithValues: next.map { ($0.id, $0.text.utf16.count) })
        markdownByRowID = markdownByRowID.filter { rowIndexByID[$0.key] != nil }
        cardReplies = cardReplies.filter { rowIndexByID[$0.key] != nil }
        for row in next {
            if let old = previousIndices[row.id], previous[old] == row { continue }
            parseMarkdown(row)
        }
        rebuildFeed()
    }

    func rebuildFeed() {
        feedItems = goatBotFeedItems(rows, calendar: clock.calendar)
        var index: [String: Int] = [:]
        for (position, item) in feedItems.enumerated() {
            if case .row(let row, _) = item { index[row.id] = position }
        }
        feedIndexByRowID = index
    }

    /// Text and delivery changes keep the feed's structure, so only the one item is rewritten (no regrouping per delta).
    func refreshFeedRow(at rowIndex: Int) {
        let row = rows[rowIndex]
        guard let position = feedIndexByRowID[row.id], case .row(_, let group) = feedItems[position] else {
            rebuildFeed()
            return
        }
        feedItems[position] = .row(row, group)
    }

    func parseMarkdown(_ row: GoatBotChatRow) {
        let parts = GoatBotReplyPart.split(row)
        cardReplies[row.id] = parts
        markdownByRowID[row.id] = row.kind == .bot && parts == nil && !row.isStreaming
            ? MarkdownBlockParser.parse(row.text) : nil
    }

    // MARK: - Approvals

    public func canRespond(to approval: GoatBotApproval) -> Bool {
        approval.responseCapability == .live
            && approval.canOperate
            && !approvalsInFlight.contains(approval.requestID)
            && !closedApprovalIDs.contains(approval.requestID)
    }

    /// RN ChildApproval onRespond (ChildThreadApprovals.tsx:45-86): one decision at a time; success holds the lock until
    /// the approval leaves the projection; failure and a closed request release it.
    public func respond(to approval: GoatBotApproval, decision: GoatBotApprovalDecision) async {
        guard canRespond(to: approval), let bot, let chatID else { return }
        let requestID = approval.requestID
        approvalsInFlight.insert(requestID)
        approvalErrors[requestID] = nil
        let captured = generation
        do {
            try await service.respondToApproval(botID: bot.id, chatID: chatID, requestID: requestID, decision: decision)
        } catch GoatBotServiceError.requestNoLongerOpen {
            guard captured == generation else { return }
            approvalsInFlight.remove(requestID)
            closedApprovalIDs.insert(requestID)
        } catch is CancellationError {
            guard captured == generation else { return }
            approvalsInFlight.remove(requestID)
        } catch {
            guard captured == generation else { return }
            approvalsInFlight.remove(requestID)
            let message = Self.message(for: error)
            approvalErrors[requestID] = message.isEmpty ? GoatBotApprovalCopy.failedFallback : message
        }
    }

    // MARK: - Artifacts and chats

    public func openArtifact(_ artifact: GoatBotArtifactRef) {
        // An artifact without its own machine is the open chat's (RN passes the chat's environmentId,
        // GoatBotNativeFeed.tsx:690-697).
        let owned = artifact.machineID != nil ? artifact : GoatBotArtifactRef(
            artifactID: artifact.artifactID, title: artifact.title, version: artifact.version,
            machineLabel: artifact.machineLabel, machineID: bot?.machineID
        )
        presentedArtifact = owned
        navigation.openArtifact(owned)
    }

    public func dismissArtifact() { presentedArtifact = nil }

    /// RN shows the tab strip only with two or more open chats on a supporting host.
    public var showsChatSwitcher: Bool { bot?.chatTabsSupported == true && chats.count > 1 }

    public var canOpenNewChat: Bool { bot?.chatTabsSupported == true && bot?.isConnected == true }

    public func newChat() async {
        guard canOpenNewChat, let bot else { return }
        let captured = generation
        do {
            let chat = try await service.openChat(botID: bot.id)
            guard captured == generation else { return }
            chats.append(chat)
            selectChat(chat.id)
        } catch {
            guard captured == generation, !(error is CancellationError) else { return }
            banner = Self.message(for: error)
        }
    }

    /// Long press on any tab but the first asks first (MobileBotChatSwitcher.tsx:176-181).
    public func requestCloseChat(_ id: String) {
        guard let first = chats.first, first.id != id, chats.contains(where: { $0.id == id }) else { return }
        pendingCloseChatID = id
    }

    public func cancelCloseChat() { pendingCloseChatID = nil }

    public func confirmCloseChat() async {
        guard let id = pendingCloseChatID, let bot else { return }
        pendingCloseChatID = nil
        let captured = generation
        do {
            try await service.closeChat(botID: bot.id, chatID: id)
            guard captured == generation else { return }
            chats.removeAll { $0.id == id }
            if chatID == id, let first = chats.first { switchChat(to: first.id, clearRows: true) }
        } catch {
            guard captured == generation, !(error is CancellationError) else { return }
            banner = Self.message(for: error)
        }
    }

    // MARK: - Helpers

    static func message(for error: any Error) -> String {
        if let serviceError = error as? GoatBotServiceError { return serviceError.message }
        return error.localizedDescription
    }
}

