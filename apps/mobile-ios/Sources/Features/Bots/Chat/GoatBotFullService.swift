import Foundation

/// Host operations the native GOAT Bot chat and bot Home need. A later transport wave maps host payloads into these types;
/// this lane ships the protocol and the preview fixture behind it.
public protocol GoatBotFullServicing: Sendable {
    /// Takes the chat on screen as the thread whose reply text comes through while it is written.
    var focusSurface: (any ThreadFocusSurfaceClient)? { get }
    func listBots() async throws -> [GoatBotFullBot]
    func loadChat(botID: String, chatID: String) async throws -> GoatBotChatSnapshot
    /// The messages saved on this phone, to read while the computer has not answered.
    func savedChat(botID: String, chatID: String) async -> GoatBotChatSnapshot?
    func loadOlderChat(botID: String, chatID: String, before: UInt64) async throws -> GoatBotChatSnapshot
    func loadOlderChat(botID: String, chatID: String, before: UInt64, limit: Int) async throws -> GoatBotChatSnapshot
    /// Live feed operations for one chat. Ending the consumer (task cancellation) terminates the stream.
    func chatEvents(botID: String, chatID: String) -> AsyncThrowingStream<GoatBotStreamEvent, any Error>
    func send(botID: String, chatID: String, text: String, attachments: [ComposerAttachmentItem], clientKey: String) async throws
    /// `mode` is the wire word for how the message joins a running turn: followup, steer or collect.
    func send(botID: String, chatID: String, text: String, attachments: [ComposerAttachmentItem], clientKey: String, mode: String?) async throws
    /// The same with the message it quotes.
    func send(
        botID: String, chatID: String, text: String, attachments: [ComposerAttachmentItem], clientKey: String, mode: String?, quote: GoatQuotedMessage?
    ) async throws
    /// Whether a message for this chat could go out now.
    func canReach(botID: String, chatID: String) async -> Bool
    /// Moves a message the host has queued into the running turn.
    func steerQueued(botID: String, chatID: String, inputID: String) async throws
    func cancelQueued(botID: String, chatID: String, inputID: String) async throws
    /// Changes the words of a message the host has queued. It keeps its files and its place.
    func editQueued(botID: String, chatID: String, inputID: String, text: String) async throws
    /// Returns what the person needs for a step they took over.
    func answerPersonRequest(botID: String, chatID: String, requestID: String, answer: GoatBotPersonAnswer) async throws -> InboxHandoffHuman?
    func stopTurn(botID: String, chatID: String) async throws
    func resetSession(botID: String, chatID: String) async throws
    func resetBotMemory(botID: String) async throws
    func respondToApproval(botID: String, chatID: String, requestID: String, decision: GoatBotApprovalDecision) async throws
    func answerQuestion(botID: String, chatID: String, requestID: String, answers: [String: ThreadUserInputAnswer]) async throws
    func dismissQuestion(botID: String, chatID: String, requestID: String) async throws
    func markChatRead(botID: String, chatID: String, visitedAt: Date?) async throws
    func openChat(botID: String) async throws -> GoatBotChat
    func closeChat(botID: String, chatID: String) async throws
    func reopenChat(botID: String, chatID: String) async throws -> GoatBotChat
    func dismissBriefing(botID: String, briefingID: String) async throws
    func markBriefingRead(botID: String, briefingID: String) async throws
    func snoozeBriefingItem(botID: String, briefingID: String, causeKey: String, duration: GoatBotSnoozeDuration) async throws
    func muteBriefingItem(botID: String, briefingID: String, causeKey: String) async throws
    func loadHome(botID: String) async throws -> GoatBotHomeSnapshot
    func setRoutineEnabled(botID: String, routineID: String, enabled: Bool) async throws -> GoatBotRoutine
    func runRoutineNow(botID: String, routineID: String) async throws
    /// RN scheduledTasks.upsert with checkInRoutineInput (MobileBotCheckInForm.tsx:76-115): creates or updates the bot's
    /// one check-in, keyed by its thread.
    func upsertCheckIn(botID: String, botThreadID: String, timeOfDay: String, weekdays: [Int]) async throws
    /// RN scheduledTasks.delete (MobileBotRoutines.tsx:269-284).
    func deleteRoutine(botID: String, routineID: String) async throws
    /// Updates the bot's (or chat tab's) active model / effort / runtime selection via `update_bot` or `change_thread`.
    func updateModel(botID: String, chatID: String, configuration: ComposerConfiguration) async throws -> GoatBotModelState
    func listProposals(botID: String) async throws -> [GoatBotProposal]
    func resolveProposal(botID: String, proposalID: String, accept: Bool) async throws -> GoatBotProposalResolution
    func listBotFiles(botID: String) async throws -> GoatBotFilesListing
    func readBotFilePreview(botID: String, file: GoatBotArtifactFile) async throws -> GoatBotFilePreview
    func isRosterSyncing(machineID: String?) async -> Bool
    /// Names the connection the chat is read on; nil while its computer cannot be asked.
    func connectionID(botID: String, chatID: String) -> String?
}

public extension GoatBotFullServicing {
    func connectionID(botID: String, chatID: String) -> String? { nil }
    func send(botID: String, chatID: String, text: String, attachments: [ComposerAttachmentItem], clientKey: String, mode: String?) async throws {
        try await send(botID: botID, chatID: chatID, text: text, attachments: attachments, clientKey: clientKey)
    }
    /// A service without quotes sends the quote as text above the message.
    func send(
        botID: String, chatID: String, text: String, attachments: [ComposerAttachmentItem], clientKey: String, mode: String?, quote: GoatQuotedMessage?
    ) async throws {
        try await send(
            botID: botID, chatID: chatID, text: quote?.fallbackText(text) ?? text, attachments: attachments, clientKey: clientKey, mode: mode
        )
    }
    var focusSurface: (any ThreadFocusSurfaceClient)? { nil }
    func canReach(botID: String, chatID: String) async -> Bool { true }
    func savedChat(botID: String, chatID: String) async -> GoatBotChatSnapshot? { nil }
    func steerQueued(botID: String, chatID: String, inputID: String) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "steerQueued")
    }
    func cancelQueued(botID: String, chatID: String, inputID: String) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "cancelQueued")
    }
    func editQueued(botID: String, chatID: String, inputID: String, text: String) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "editQueued")
    }
    func answerPersonRequest(
        botID: String, chatID: String, requestID: String, answer: GoatBotPersonAnswer
    ) async throws -> InboxHandoffHuman? {
        throw GoatCoreError.coreBindingNotAttached(operation: "answerPersonRequest")
    }
    func markBriefingRead(botID: String, briefingID: String) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "markBriefingRead")
    }
    func isRosterSyncing(machineID: String?) async -> Bool { false }
    func reopenChat(botID: String, chatID: String) async throws -> GoatBotChat {
        throw GoatCoreError.coreBindingNotAttached(operation: "reopenChat")
    }
    func loadOlderChat(botID: String, chatID: String, before: UInt64) async throws -> GoatBotChatSnapshot {
        GoatBotChatSnapshot(botID: botID, chatID: chatID, rows: [], hasMoreHistory: false, oldestSeq: nil)
    }
    func loadOlderChat(botID: String, chatID: String, before: UInt64, limit: Int) async throws -> GoatBotChatSnapshot {
        try await loadOlderChat(botID: botID, chatID: chatID, before: before)
    }
    func answerQuestion(botID: String, chatID: String, requestID: String, answers: [String: ThreadUserInputAnswer]) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "answerQuestion")
    }
    func dismissQuestion(botID: String, chatID: String, requestID: String) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "dismissQuestion")
    }
    func markChatRead(botID: String, chatID: String, visitedAt: Date?) async throws {}
    func listProposals(botID: String) async throws -> [GoatBotProposal] { [] }
    func resolveProposal(botID: String, proposalID: String, accept: Bool) async throws -> GoatBotProposalResolution {
        throw GoatCoreError.coreBindingNotAttached(operation: "resolveProposal")
    }
    func listBotFiles(botID: String) async throws -> GoatBotFilesListing {
        GoatBotFilesListing(files: [], truncated: false, supported: false)
    }
    func readBotFilePreview(botID: String, file: GoatBotArtifactFile) async throws -> GoatBotFilePreview {
        throw GoatCoreError.coreBindingNotAttached(operation: "readBotFilePreview")
    }
}

public extension GoatBotFullServicing {
    func updateModel(botID: String, chatID: String, configuration: ComposerConfiguration) async throws -> GoatBotModelState {
        throw GoatCoreError.coreBindingNotAttached(operation: "updateModel")
    }
}

// MARK: - Preview service

/// In-memory service over GoatBotFullFixtures for previews and the design renders. One stream continuation per chat,
/// finished when its consumer goes away. Over the Preview workspace client it lists the demo's main chat first, then
/// the workspace roster's own members with their ids and machines, so a roster tap (which names the member's machine)
/// opens that member.
public actor PreviewGoatBotFullService: GoatBotFullServicing {
    private var chats: [String: GoatBotChatSnapshot] = [:]
    private var lastVisitedByChat: [String: Date] = [:]
    private var homes: [String: GoatBotHomeSnapshot] = [:]
    private var continuations: [String: (id: Int, continuation: AsyncThrowingStream<GoatBotStreamEvent, any Error>.Continuation)] = [:]
    private var nextStreamID = 0
    private var nextChatNumber = 1
    private let workspaceClient: (any GoatCoreClientProtocol)?
    /// The roster members listed from the workspace, by id.
    private var rosterMembers: [String: GoatBotFullBot] = [:]

    public init(workspaceClient: (any GoatCoreClientProtocol)? = nil) {
        self.workspaceClient = workspaceClient
    }

    private static func key(_ botID: String, _ chatID: String) -> String { "\(botID)/\(chatID)" }

    /// Set when the workspace is Demo Mode's: its own main bot and chats, and replies that are finished and kept.
    private var isDemoMode: Bool { (workspaceClient as? PreviewGoatCoreClient)?.demoMode != nil }

    private func snapshot(_ botID: String, _ chatID: String) -> GoatBotChatSnapshot {
        let normalized = HostScopedThreadID.rawThreadID(from: botID)
        if let stored = chats[Self.key(botID, chatID)] ?? chats[Self.key(normalized, chatID)] { return stored }
        if isDemoMode {
            let sample = DemoModeFixtures.botChat(botID: botID, chatID: chatID)
            chats[Self.key(botID, chatID)] = sample
            return sample
        }
        let fresh = (rosterMembers[botID] ?? rosterMembers[normalized]).map { Self.memberChat($0, chatID: chatID) }
            ?? GoatBotFullFixtures.chat(botID: normalized, chatID: chatID)
        chats[Self.key(botID, chatID)] = fresh
        return fresh
    }

    private func home(_ botID: String) -> GoatBotHomeSnapshot {
        let normalized = HostScopedThreadID.rawThreadID(from: botID)
        if let stored = homes[botID] ?? homes[normalized] { return stored }
        if isDemoMode {
            let sample = DemoModeFixtures.botHome(botID: botID, machineName: (rosterMembers[botID] ?? rosterMembers[normalized])?.machineName)
            homes[botID] = sample
            return sample
        }
        // The demo's hosts report routine create, edit and delete, and the phone holds settings:write.
        let access = GoatBotRoutineAccess(crud: true, canWrite: true, botThreadID: botID)
        let fresh = (rosterMembers[botID] ?? rosterMembers[normalized]).map {
            GoatBotHomeSnapshot(botID: botID, machineLabel: $0.machineName, routines: [], channels: .ready([]), routineAccess: access)
        } ?? GoatBotFullFixtures.home(botID: normalized, routineAccess: access)
        homes[botID] = fresh
        return fresh
    }

    private func emit(_ botID: String, _ chatID: String, _ event: GoatBotStreamEvent) {
        continuations[Self.key(botID, chatID)]?.continuation.yield(event)
    }

    public func listBots() async throws -> [GoatBotFullBot] {
        guard let workspaceClient else { return GoatBotFullFixtures.bots }
        let snapshot = try await workspaceClient.loadWorkspaceSnapshot()
        let members = BotRosterLayout(snapshot.bots).members
            .map { bot in
                let machine = snapshot.machines.first { $0.id == bot.machineID }
                return GoatBotFullBot(
                    id: bot.id,
                    name: bot.name,
                    machineName: machine?.name ?? bot.machineID,
                    machineID: bot.machineID,
                    isConnected: machine.map { $0.status != .offline } ?? false,
                    chats: [GoatBotChat(id: "chat-\(bot.id)", title: bot.name)],
                    face: bot.face
                )
            }
        rosterMembers = Dictionary(members.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        return (isDemoMode ? [DemoModeFixtures.mainBot] : Array(GoatBotFullFixtures.bots.prefix(1))) + members
    }

    private static func memberChat(_ bot: GoatBotFullBot, chatID: String) -> GoatBotChatSnapshot {
        let at = GoatBotFullFixtures.referenceDate
        return GoatBotChatSnapshot(
            botID: bot.id,
            chatID: chatID,
            rows: [
                GoatBotChatRow(id: "\(chatID)-u", kind: .user, text: "Status?", createdAt: at.addingTimeInterval(-600)),
                GoatBotChatRow(id: "\(chatID)-b", kind: .bot, text: "\(bot.name) is idle.", createdAt: at.addingTimeInterval(-540)),
            ]
        )
    }

    public func loadChat(botID: String, chatID: String) async throws -> GoatBotChatSnapshot {
        snapshot(botID, chatID)
    }

    public nonisolated func chatEvents(botID: String, chatID: String) -> AsyncThrowingStream<GoatBotStreamEvent, any Error> {
        let (stream, continuation) = AsyncThrowingStream<GoatBotStreamEvent, any Error>.makeStream()
        let key = Self.key(botID, chatID)
        Task { await self.register(key, continuation) }
        return stream
    }

    /// Replaces the chat's stream; a finished stream later drops only its own slot, never its replacement.
    private func register(_ key: String, _ continuation: AsyncThrowingStream<GoatBotStreamEvent, any Error>.Continuation) {
        nextStreamID += 1
        let id = nextStreamID
        continuation.onTermination = { [weak self] _ in
            guard let self else { return }
            Task { await self.dropContinuation(key, id: id) }
        }
        let previous = continuations[key]
        continuations[key] = (id, continuation)
        previous?.continuation.finish()
    }

    private func dropContinuation(_ key: String, id: Int) {
        if continuations[key]?.id == id { continuations[key] = nil }
    }

    public func send(
        botID: String,
        chatID: String,
        text: String,
        attachments: [ComposerAttachmentItem],
        clientKey: String
    ) async throws {
        emit(botID, chatID, .delivery(rowID: clientKey, .sent))
        if isDemoMode { return replyInDemo(botID: botID, chatID: chatID, text: text, clientKey: clientKey) }
        let reply = GoatBotChatRow(
            id: "reply-\(clientKey)",
            kind: .bot,
            text: "",
            createdAt: GoatBotFullFixtures.referenceDate,
            isStreaming: true
        )
        emit(botID, chatID, .insertRow(reply))
        emit(botID, chatID, .appendText(rowID: reply.id, offset: 0, text: "Got it"))
        emit(botID, chatID, .appendText(rowID: reply.id, offset: 6, text: " — working on it."))
        emit(botID, chatID, .finishRow(rowID: reply.id))
    }

    public func cancelQueued(botID: String, chatID: String, inputID: String) async throws {
        emit(botID, chatID, .removeRow(rowID: inputID))
    }

    /// The answer comes at once and the chat keeps both messages, so they are still there when the chat opens again.
    private func replyInDemo(botID: String, chatID: String, text: String, clientKey: String) {
        let now = Date(), current = snapshot(botID, chatID)
        let words = DemoModeText.sampleReply.string()
        func reply(_ text: String, isStreaming: Bool) -> GoatBotChatRow {
            GoatBotChatRow(id: "reply-\(clientKey)", kind: .bot, text: text, createdAt: now.addingTimeInterval(1), isStreaming: isStreaming)
        }
        chats[Self.key(botID, chatID)] = GoatBotChatSnapshot(
            botID: botID,
            chatID: chatID,
            rows: current.rows + [
                GoatBotChatRow(id: clientKey, kind: .user, text: text, createdAt: now, delivery: .sent), reply(words, isStreaming: false),
            ],
            approvals: current.approvals,
            questions: current.questions
        )
        emit(botID, chatID, .insertRow(reply("", isStreaming: true)))
        emit(botID, chatID, .appendText(rowID: "reply-\(clientKey)", offset: 0, text: words))
        emit(botID, chatID, .finishRow(rowID: "reply-\(clientKey)"))
    }

    public func reopenChat(botID: String, chatID: String) async throws -> GoatBotChat {
        GoatBotChat(id: chatID, title: rosterMembers[botID]?.name ?? "GOAT Bot")
    }

    public func stopTurn(botID: String, chatID: String) async throws {
        emit(botID, chatID, .liveStatus(nil))
        emit(botID, chatID, .turnRunning(false))
    }

    public func resetSession(botID: String, chatID: String) async throws {}

    public func resetBotMemory(botID: String) async throws {}

    public func respondToApproval(
        botID: String,
        chatID: String,
        requestID: String,
        decision: GoatBotApprovalDecision
    ) async throws {
        let current = snapshot(botID, chatID)
        guard current.approvals.contains(where: { $0.requestID == requestID }) else {
            throw GoatBotServiceError.requestNoLongerOpen
        }
        let remaining = current.approvals.filter { $0.requestID != requestID }
        chats[Self.key(botID, chatID)] = GoatBotChatSnapshot(
            botID: botID,
            chatID: chatID,
            rows: current.rows,
            approvals: remaining,
            questions: current.questions,
            liveStatus: current.liveStatus,
            turnRunning: current.turnRunning,
            briefing: current.briefing,
            lastVisitedAt: lastVisitedByChat[Self.key(botID, chatID)] ?? current.lastVisitedAt,
            hasUnreadAtOpen: current.hasUnreadAtOpen
        )
        emit(botID, chatID, .approvals(remaining))
    }

    public func answerQuestion(
        botID: String,
        chatID: String,
        requestID: String,
        answers: [String: ThreadUserInputAnswer]
    ) async throws {
        let current = snapshot(botID, chatID)
        guard current.questions.contains(where: { $0.requestID == requestID }) else {
            throw GoatBotServiceError.requestNoLongerOpen
        }
        let remaining = current.questions.filter { $0.requestID != requestID }
        chats[Self.key(botID, chatID)] = GoatBotChatSnapshot(
            botID: botID,
            chatID: chatID,
            rows: current.rows,
            approvals: current.approvals,
            questions: remaining,
            liveStatus: current.liveStatus,
            turnRunning: current.turnRunning,
            briefing: current.briefing,
            lastVisitedAt: lastVisitedByChat[Self.key(botID, chatID)] ?? current.lastVisitedAt,
            hasUnreadAtOpen: current.hasUnreadAtOpen
        )
        emit(botID, chatID, .questions(remaining))
    }

    public func dismissQuestion(botID: String, chatID: String, requestID: String) async throws {
        let current = snapshot(botID, chatID)
        guard current.questions.contains(where: { $0.requestID == requestID }) else {
            throw GoatBotServiceError.requestNoLongerOpen
        }
        let remaining = current.questions.filter { $0.requestID != requestID }
        chats[Self.key(botID, chatID)] = GoatBotChatSnapshot(
            botID: botID,
            chatID: chatID,
            rows: current.rows,
            approvals: current.approvals,
            questions: remaining,
            liveStatus: current.liveStatus,
            turnRunning: current.turnRunning,
            briefing: current.briefing,
            lastVisitedAt: lastVisitedByChat[Self.key(botID, chatID)] ?? current.lastVisitedAt,
            hasUnreadAtOpen: current.hasUnreadAtOpen
        )
        emit(botID, chatID, .questions(remaining))
    }

    public func markChatRead(botID: String, chatID: String, visitedAt: Date?) async throws {
        let key = Self.key(botID, chatID)
        lastVisitedByChat[key] = visitedAt ?? Date()
    }

    public func openChat(botID: String) async throws -> GoatBotChat {
        defer { nextChatNumber += 1 }
        return GoatBotChat(id: "chat-new-\(nextChatNumber)", title: "New chat")
    }

    public func closeChat(botID: String, chatID: String) async throws {
        chats[Self.key(botID, chatID)] = nil
    }

    public func dismissBriefing(botID: String, briefingID: String) async throws {}
    public func markBriefingRead(botID: String, briefingID: String) async throws {}

    public func snoozeBriefingItem(
        botID: String,
        briefingID: String,
        causeKey: String,
        duration: GoatBotSnoozeDuration
    ) async throws {}

    public func muteBriefingItem(botID: String, briefingID: String, causeKey: String) async throws {}

    public func loadHome(botID: String) async throws -> GoatBotHomeSnapshot { home(botID) }

    public func setRoutineEnabled(botID: String, routineID: String, enabled: Bool) async throws -> GoatBotRoutine {
        let current = home(botID)
        guard let index = current.routines.firstIndex(where: { $0.id == routineID }) else {
            throw GoatBotServiceError.failed("Routine not found")
        }
        var routines = current.routines
        routines[index].enabled = enabled
        store(current, routines: routines)
        return routines[index]
    }

    public func runRoutineNow(botID: String, routineID: String) async throws {}

    public func upsertCheckIn(botID: String, botThreadID: String, timeOfDay: String, weekdays: [Int]) async throws {
        let current = home(botID)
        let id = GoatBotCheckIn.routineID(botThreadID: botThreadID)
        let checkIn = GoatBotRoutine(
            id: id,
            title: GoatBotCheckIn.title,
            prompt: GoatBotCheckIn.prompt,
            schedule: .daily(weekdays: GoatBotCheckIn.normalized(weekdays), timeOfDay: timeOfDay),
            enabled: true
        )
        store(current, routines: current.routines.filter { $0.id != id } + [checkIn])
    }

    public func deleteRoutine(botID: String, routineID: String) async throws {
        let current = home(botID)
        guard current.routines.contains(where: { $0.id == routineID }) else {
            throw GoatBotServiceError.failed("Routine not found")
        }
        store(current, routines: current.routines.filter { $0.id != routineID })
    }

    public func updateModel(
        botID: String,
        chatID: String,
        configuration: ComposerConfiguration
    ) async throws -> GoatBotModelState {
        let models = PreviewGoatCoreFixtures.sampleModels
        let matched = ComposerModelOption.resolve(
            in: models,
            modelID: configuration.modelID,
            providerInstanceID: configuration.providerInstanceID
        )
        return GoatBotModelState(
            providerID: matched?.providerLabel,
            configuration: configuration,
            availableModels: models,
            canChange: true
        )
    }

    public func listProposals(botID: String) async throws -> [GoatBotProposal] { [] }

    public func resolveProposal(
        botID: String,
        proposalID: String,
        accept: Bool
    ) async throws -> GoatBotProposalResolution {
        GoatBotProposalResolution(
            proposalID: proposalID,
            status: accept ? .accepted : .dismissed,
            createdBotID: accept ? "bot_proposal_\(proposalID)" : nil
        )
    }

    public func listBotFiles(botID: String) async throws -> GoatBotFilesListing {
        if isDemoMode { return GoatBotFilesListing(files: [], truncated: false, supported: true, machineLabel: home(botID).machineLabel) }
        let now = GoatBotFullFixtures.referenceDate
        return GoatBotFilesListing(
            files: [
                GoatBotArtifactFile(
                    relativePath: "reports/release-checklist.md",
                    sizeBytes: 3_482,
                    modifiedAt: now.addingTimeInterval(-900),
                    mimeType: "text/markdown",
                    artifactID: GoatBotFullFixtures.artifact.artifactID,
                    artifactKind: "markdown",
                    latestVersion: 2
                ),
            ],
            truncated: false,
            supported: true,
            machineLabel: home(botID).machineLabel
        )
    }

    public func readBotFilePreview(botID: String, file: GoatBotArtifactFile) async throws -> GoatBotFilePreview {
        let sizeDetail = file.sizeLabel.map { " (\($0))" } ?? ""
        return .text("# \(file.fileName)\nPreview from demo workspace\(sizeDetail).", truncated: false)
    }

    private func store(_ current: GoatBotHomeSnapshot, routines: [GoatBotRoutine]) {
        homes[current.botID] = GoatBotHomeSnapshot(
            botID: current.botID,
            machineLabel: current.machineLabel,
            routines: routines,
            channels: current.channels,
            routineAccess: current.routineAccess
        )
    }
}

