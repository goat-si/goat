import Foundation

/// The state behind the Pool card, member editor, draft reply, delegated approvals and held queue of the open chat.
public struct GoatBotParityStore: Sendable, Equatable {
    static let dismissedFailoversKey = "goat.pool-failovers-dismissed.v1"
    static let maxDismissedFailovers = 16

    public internal(set) var live = GoatBotParityState()
    public internal(set) var poolPhase: GoatBotPoolPhase = .idle
    public internal(set) var dismissedFailovers: [String] = UserDefaults.standard.stringArray(forKey: dismissedFailoversKey) ?? []

    public internal(set) var childInFlight: Set<String> = []
    public internal(set) var childErrors: [String: String] = [:]

    /// The queue has been held longer than the grace period, so Send now shows.
    public internal(set) var isQueueStuck = false
    public internal(set) var isResumingQueue = false
    public internal(set) var queueFailed = false
    /// RN QUEUED_SEND_NOW_GRACE_MS: an ordinary message passes through the queue this fast.
    var queueGrace: Duration = .milliseconds(1500)
    /// The bot has not ended its turn within this time after a Stop (ThreadRunStopCoordinator uses the same).
    var stopGrace: Duration = .seconds(5)
    public internal(set) var isStopUnanswered = false

    public internal(set) var isMovingHome = false
    public internal(set) var homeMoveError: String?

    /// Draft replies of the briefing on screen, by item cause key.
    public internal(set) var drafts: [String: GoatBotProactiveDraft] = [:]
    public internal(set) var draftReply: GoatBotDraftReply?

    public internal(set) var memberEditor: GoatBotMemberEditor?
    public internal(set) var memberError: String?

    mutating func resetForChatSwitch() {
        var next = GoatBotParityStore()
        next.dismissedFailovers = dismissedFailovers
        next.queueGrace = queueGrace
        next.stopGrace = stopGrace
        self = next
    }
}

public struct GoatBotMemberEditor: Sendable, Equatable, Identifiable {
    public let id: String
    public let source: GoatBotMemberEditorSource
    public var profile: GoatBotMemberProfile
    public var isSaving = false
    public var isUploading = false
    public var error: String?

    public init(id: String, source: GoatBotMemberEditorSource) {
        self.id = id
        self.source = source
        profile = source.profile
    }

    public var canSave: Bool {
        !isSaving && !isUploading && !profile.name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }
}

/// One thing that keeps the bot from working, with at most one fix (`diagnoseGoatBot`).
struct GoatBotHomeStatusLine: Identifiable, Equatable {
    enum Kind: String { case home, model, work }
    enum Action: Equatable {
        case moveHome(GoatBotHomeMove)
        case openChat
        case openThread(String)
    }

    var id: String { kind.rawValue }
    let kind: Kind
    let text: String
    let isError: Bool
    var action: Action?
}

extension GoatBotFullViewModel {
    /// The workspace client's calls, handed to the chat the way `botWorkClient` is. Preview clients provide none.
    var parityClient: (any GoatBotParityClientProtocol)? { liveVoiceClient as? any GoatBotParityClientProtocol }

    var parityTaskID: String { "\(generation)|\(bot?.id ?? "")|\(chatID ?? "")" }

    /// Follows the host until the chat changes or the screen goes away.
    func followParity() async {
        guard let parityClient, let bot, let chatID else { return }
        let captured = generation
        for await state in parityClient.goatBotParityUpdates(botID: canonicalServiceBotID(for: bot), chatID: chatID) {
            guard captured == generation, !Task.isCancelled else { return }
            applyParity(state)
        }
    }

    func applyParity(_ state: GoatBotParityState) {
        guard parity.live != state else { return }
        var next = parity
        let wasHeld = next.live.isQueueHeld
        let wasOffline = next.live.isHomeOffline
        next.live = state
        next.poolPhase = next.poolPhase.reconciled(with: state.pool?.primarySet)
        let open = Set(state.childApprovals.map(\.id))
        next.childInFlight.formIntersection(open)
        next.childErrors = next.childErrors.filter { open.contains($0.key) }
        if !state.isQueueHeld {
            next.isQueueStuck = false
            next.queueFailed = false
        }
        if !state.isHomeOffline { next.homeMoveError = nil }
        let hasNewsOfBriefing = next.live.briefing != parity.live.briefing
        parity = next
        if hasNewsOfBriefing { applyPushedBriefing(state.briefing) }
        if state.isHomeOffline != wasOffline {
            bot?.isConnected = !state.isHomeOffline
            pumpOutbox()
        }
        guard state.isQueueHeld != wasHeld else { return }
        taskBox.set("queueGrace", state.isQueueHeld ? Task { [weak self, grace = next.queueGrace, captured = generation] in
            try? await Task.sleep(for: grace)
            guard let self, !Task.isCancelled, captured == self.generation, self.parity.live.isQueueHeld else { return }
            self.parity.isQueueStuck = true
        } : nil)
    }

    // MARK: - Pool primary computer

    /// The failover notice to show; nil once this failover was dismissed on this phone.
    var visibleFailover: GoatBotPoolFailover? {
        guard bot?.isMain == true, let notice = parity.live.pool?.failover, !parity.dismissedFailovers.contains(notice.id) else { return nil }
        return notice
    }

    func dismissFailover(_ id: String, defaults: UserDefaults = .standard) {
        guard !parity.dismissedFailovers.contains(id) else { return }
        parity.dismissedFailovers = Array((parity.dismissedFailovers + [id]).suffix(GoatBotParityStore.maxDismissedFailovers))
        defaults.set(parity.dismissedFailovers, forKey: GoatBotParityStore.dismissedFailoversKey)
    }

    func togglePoolChoices() {
        if case .switching = parity.poolPhase { return }
        parity.poolPhase = parity.poolPhase == .choosing ? .idle : .choosing
    }

    /// Picking the current choice closes the list. Any other asks first.
    func pickPoolPrimary(_ target: String?) {
        parity.poolPhase = target == parity.live.pool?.primarySet ? .idle : .confirming(target: target)
    }

    func cancelPoolChange() { parity.poolPhase = .idle }

    func setPoolPrimary(_ target: String?, previous: String?) async {
        if case .switching = parity.poolPhase { return }
        guard let parityClient, let bot else { return }
        let captured = generation
        parity.poolPhase = .switching(target: target, previous: previous)
        do {
            let chosen = try await parityClient.goatBotSetPoolPrimary(botID: canonicalServiceBotID(for: bot), nodeID: target)
            guard captured == generation else { return }
            parity.poolPhase = .done(target: chosen, previous: previous, seen: parity.live.pool?.primarySet)
        } catch {
            guard captured == generation else { return }
            parity.poolPhase = .failed(target: target, previous: previous, message: Self.parityMessage(error))
        }
    }

    // MARK: - Delegated approvals

    /// One answer per approval at a time. Success keeps the card locked until the inbox drops it.
    func respond(toChild child: GoatBotChildApproval, decision: GoatBotApprovalDecision) async {
        guard let parityClient, child.approval.canOperate, child.approval.responseCapability == .live,
              parity.childInFlight.insert(child.id).inserted else { return }
        let captured = generation
        parity.childErrors[child.id] = nil
        do {
            try await parityClient.goatBotRespondToChildApproval(id: child.id, decision: decision)
        } catch {
            guard captured == generation else { return }
            parity.childInFlight.remove(child.id)
            parity.childErrors[child.id] = Self.parityMessage(error) ?? GoatBotApprovalCopy.failedFallback
        }
    }

    // MARK: - Held queue

    func sendQueuedNow() async {
        guard let parityClient, let bot, let chatID, chatCanSend, parity.isQueueStuck, !parity.isResumingQueue else { return }
        let captured = generation
        parity.isResumingQueue = true
        parity.queueFailed = false
        var failed = false
        do { try await parityClient.goatBotResumeQueue(botID: canonicalServiceBotID(for: bot), chatID: chatID) }
        catch { failed = true }
        guard captured == generation else { return }
        parity.isResumingQueue = false
        parity.queueFailed = failed && parity.live.isQueueHeld
    }

    // MARK: - Status lines

    /// Only what needs attention; a bot that can work shows none.
    func homeStatusLines(locale: Locale) -> [GoatBotHomeStatusLine] {
        guard let bot else { return [] }
        let copy = GoatBotParityCopy(locale)
        guard bot.isConnected, !parity.live.isHomeOffline else {
            let computer = machineLabel.isEmpty ? bot.machineName : machineLabel
            return [GoatBotHomeStatusLine(
                kind: .home, text: copy.homeOffline(computer), isError: true,
                action: bot.isMain ? parity.live.homeMove.map { .moveHome($0) } : nil
            )]
        }
        var lines: [GoatBotHomeStatusLine] = []
        if let model = parity.live.unavailableModel {
            lines.append(GoatBotHomeStatusLine(kind: .model, text: copy.modelUnavailable(model), isError: true))
        }
        let raw = HostScopedThreadID.rawThreadID(from:)
        let chatIDs = Set(chats.map { raw($0.id) })
        let threads = homeWorkThreads + homeNestedThreads
        let lineage = GoatBotThreadLineage(threads)
        let shown = Set(parity.live.childApprovals.map { raw($0.threadID) })
        let started = threads.filter { !shown.contains(raw($0.id)) && lineage.isStarted($0, by: chatIDs) }
        let toApprove = started.filter { $0.status == .approval }
        let toAnswer = started.filter { $0.status == .input }
        let inChat = approvals.count + parity.live.childApprovals.count + questions.count + personRequests.count
        let text = copy.waiting(
            approvals: approvals.count + parity.live.childApprovals.count + toApprove.count, answers: questions.count + personRequests.count + toAnswer.count
        )
        if !text.isEmpty {
            let action: GoatBotHomeStatusLine.Action? = inChat > 0 ? .openChat : (toApprove + toAnswer).first.map { .openThread($0.id) }
            lines.append(GoatBotHomeStatusLine(kind: .work, text: text, isError: false, action: action))
        }
        return lines
    }

    func moveHome(to move: GoatBotHomeMove) async {
        guard let parityClient, !parity.isMovingHome else { return }
        let captured = generation
        parity.isMovingHome = true
        parity.homeMoveError = nil
        do { try await parityClient.goatBotMoveHome(environmentID: move.environmentID) }
        catch {
            guard captured == generation else { return }
            parity.isMovingHome = false
            parity.homeMoveError = Self.parityMessage(error)
            return
        }
        let listed = (try? await service.listBots()) ?? []
        guard captured == generation else { return }
        parity.isMovingHome = false
        guard let target = listed.first(where: { $0.isMain && $0.isConnected && $0.machineID == move.environmentID }) else {
            parity.homeMoveError = GoatBotParityCopy(GoatL10n.activeLocale).homeMovedNotListed(move.label)
            return
        }
        // The route named the bot on the computer that is offline. Coming back must open this one.
        if requestedBotID != nil { requestedBotID = target.id }
        if requestedMachineID != nil { requestedMachineID = target.machineID }
        bots = listed
        open(bot: target)
        // Home is the sheet the button sits on, and the route loads Home only when that sheet appears.
        if homePhase == .idle { reloadHome() }
    }

    // MARK: - Draft replies

    func loadBriefingDrafts() async {
        guard let parityClient, let bot, let briefing else { return }
        let captured = generation
        guard let drafts = try? await parityClient.goatBotBriefingDrafts(botID: canonicalServiceBotID(for: bot), briefingID: briefing.id),
              captured == generation, self.briefing?.id == briefing.id else { return }
        parity.drafts = drafts
    }

    func offersDraftReply(_ item: GoatBotBriefingItem) -> Bool {
        parity.live.canSendDrafts && parity.drafts[item.causeKey]?.canReply == true
    }

    func openDraftReply(_ item: GoatBotBriefingItem) async {
        guard parity.draftReply == nil, offersDraftReply(item), let draft = parity.drafts[item.causeKey] else { return }
        parity.draftReply = GoatBotDraftReply(draft: draft, sourceLabel: item.sourceLabel)
        await prepareDraftReply()
    }

    /// Asks the host for a one-time approval of this draft. Nothing is sent.
    func prepareDraftReply() async {
        guard let parityClient, let bot, let reply = parity.draftReply, !reply.isPreparing, !reply.isSending else { return }
        parity.draftReply?.isPreparing = true
        parity.draftReply?.error = nil
        parity.draftReply?.challenge = nil
        let result: Result<GoatBotDraftChallenge, any Error>
        do { result = .success(try await parityClient.goatBotPrepareDraft(botID: canonicalServiceBotID(for: bot), draftID: reply.id)) }
        catch { result = .failure(error) }
        guard parity.draftReply?.id == reply.id else { return }
        parity.draftReply?.isPreparing = false
        switch result {
        case .success(let challenge): parity.draftReply?.challenge = challenge
        case .failure(let error): parity.draftReply?.error = Self.parityMessage(error) ?? error.localizedDescription
        }
    }

    func editDraftReply(_ text: String) {
        guard parity.draftReply?.isSending == false else { return }
        parity.draftReply?.text = text
    }

    /// Sends the text on screen. The approval is spent by the attempt, so a failed send must be checked again before
    /// another one; the host then says whether the first reply went out.
    func sendDraftReply() async {
        guard let reply = parity.draftReply, reply.canSend, let challenge = reply.challenge else { return }
        await finishDraftReply(reply) { client, botID in
            try await client.goatBotSendDraft(botID: botID, challenge: challenge, text: reply.text)
        }
    }

    func discardDraftReply() async {
        guard let reply = parity.draftReply, !reply.isSending else { return }
        await finishDraftReply(reply) { client, botID in try await client.goatBotDiscardDraft(botID: botID, draftID: reply.id) }
    }

    func closeDraftReply() {
        guard parity.draftReply?.isSending != true else { return }
        parity.draftReply = nil
    }

    private func finishDraftReply(
        _ reply: GoatBotDraftReply, _ work: (any GoatBotParityClientProtocol, String) async throws -> Void
    ) async {
        guard let parityClient, let bot else { return }
        parity.draftReply?.isSending = true
        parity.draftReply?.error = nil
        do {
            try await work(parityClient, canonicalServiceBotID(for: bot))
            parity.drafts = parity.drafts.filter { $0.value.id != reply.id }
            if parity.draftReply?.id == reply.id { parity.draftReply = nil }
        } catch {
            guard parity.draftReply?.id == reply.id else { return }
            parity.draftReply?.isSending = false
            parity.draftReply?.challenge = nil
            parity.draftReply?.error = Self.parityMessage(error) ?? error.localizedDescription
        }
    }

    // MARK: - Member editor

    var canEditMember: Bool { bot?.isMain == false && bot?.isConnected == true && parity.live.canEditMember }

    func openMemberEditor() async {
        guard canEditMember, parity.memberEditor == nil, let parityClient, let bot else { return }
        let captured = generation
        parity.memberError = nil
        do {
            let source = try await parityClient.goatBotMemberSource(botID: canonicalServiceBotID(for: bot))
            guard captured == generation else { return }
            parity.memberEditor = GoatBotMemberEditor(id: bot.id, source: source)
        } catch {
            guard captured == generation else { return }
            parity.memberError = Self.parityMessage(error)
        }
    }

    func editMember(_ change: (inout GoatBotMemberProfile) -> Void) {
        guard var editor = parity.memberEditor, !editor.isSaving else { return }
        change(&editor.profile)
        parity.memberEditor = editor
    }

    func closeMemberEditor() {
        guard parity.memberEditor?.isSaving != true else { return }
        parity.memberEditor = nil
    }

    func uploadMemberPhoto(_ data: Data?, mimeType: String = "image/jpeg", unreadable: String) async {
        guard let parityClient, let bot, let editor = parity.memberEditor, !editor.isSaving, !editor.isUploading else { return }
        guard let data, !data.isEmpty else {
            parity.memberEditor?.error = unreadable
            return
        }
        parity.memberEditor?.isUploading = true
        parity.memberEditor?.error = nil
        do {
            let path = try await parityClient.goatBotUploadMemberPhoto(botID: canonicalServiceBotID(for: bot), data: data, mimeType: mimeType)
            guard parity.memberEditor?.id == editor.id else { return }
            parity.memberEditor?.profile.imagePath = path
        } catch {
            guard parity.memberEditor?.id == editor.id else { return }
            parity.memberEditor?.error = Self.parityMessage(error)
        }
        parity.memberEditor?.isUploading = false
    }

    /// Saves what changed. With nothing changed the editor closes and nothing is sent.
    func saveMember() async {
        guard let parityClient, let bot, let editor = parity.memberEditor, editor.canSave else { return }
        let captured = generation
        parity.memberEditor?.isSaving = true
        parity.memberEditor?.error = nil
        do {
            try await parityClient.goatBotSaveMember(
                botID: canonicalServiceBotID(for: bot), from: editor.source.profile, to: editor.profile
            )
            guard captured == generation else { return }
            parity.memberEditor = nil
            await refreshBotProfile()
        } catch {
            guard captured == generation else { return }
            parity.memberEditor?.isSaving = false
            parity.memberEditor?.error = Self.parityMessage(error)
        }
    }

    /// Takes the saved name and face into the open chat without reloading it.
    @discardableResult
    func refreshBotProfile() async -> Bool {
        let captured = generation
        guard let listed = try? await service.listBots(), captured == generation, let bot,
              let updated = listed.first(where: { matchesSeededBot($0, seededBotID: bot.id, seededMachineID: bot.machineID) }) else { return false }
        bots = listed
        self.bot = updated
        chats = updated.chats.map { withCardTitle($0) }
        // The composer sends the mode it shows with the next model change, so it must not keep the old one.
        if chatID == updated.chats.first?.id, let state = updated.modelState { activeModelState = state }
        return true
    }

    /// Nil for a cancelled call, which is not a failure to report.
    static func parityMessage(_ error: any Error) -> String? {
        error is CancellationError ? nil : translated(error) ?? GoatCoreError.userFacingMessage(for: error, fallback: message(for: error))
    }
}
