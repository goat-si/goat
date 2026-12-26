import SwiftUI

/// Bot chat calls a GOAT client provides once the bot transport lands. GoatCoreClientProtocol carries none of them
/// yet; a client that conforms to this protocol gets every call forwarded, and every call it does not implement
/// fails closed with `coreBindingNotAttached` through the defaults below.
public protocol GoatBotClientCalls: Sendable {
    func goatBotList() async throws -> [GoatBotFullBot]
    func goatBotLoadChat(botID: String, chatID: String) async throws -> GoatBotChatSnapshot
    func goatBotSavedChat(botID: String, chatID: String) async -> GoatBotChatSnapshot?
    func goatBotLoadOlderChat(botID: String, chatID: String, before: UInt64) async throws -> GoatBotChatSnapshot
    func goatBotLoadOlderChat(botID: String, chatID: String, before: UInt64, limit: Int) async throws -> GoatBotChatSnapshot
    func goatBotChatEvents(botID: String, chatID: String) -> AsyncThrowingStream<GoatBotStreamEvent, any Error>
    func goatBotSend(botID: String, chatID: String, text: String, attachments: [ComposerAttachmentItem], clientKey: String) async throws
    func goatBotSend(botID: String, chatID: String, text: String, attachments: [ComposerAttachmentItem], clientKey: String, mode: String?) async throws
    func goatBotSend(
        botID: String, chatID: String, text: String, attachments: [ComposerAttachmentItem], clientKey: String, mode: String?, quote: GoatQuotedMessage?
    ) async throws
    func goatBotCanReach(botID: String, chatID: String) async -> Bool
    func goatBotConnectionID(botID: String, chatID: String) -> String?
    func goatBotSteerQueued(botID: String, chatID: String, inputID: String) async throws
    func goatBotCancelQueued(botID: String, chatID: String, inputID: String) async throws
    func goatBotEditQueued(botID: String, chatID: String, inputID: String, text: String) async throws
    func goatBotAnswerPersonRequest(botID: String, chatID: String, requestID: String, answer: GoatBotPersonAnswer) async throws -> InboxHandoffHuman?
    func goatBotStopTurn(botID: String, chatID: String) async throws
    func goatBotResetSession(botID: String, chatID: String) async throws
    func goatBotResetMemory(botID: String) async throws
    func goatBotRespondToApproval(botID: String, chatID: String, requestID: String, decision: GoatBotApprovalDecision) async throws
    func goatBotAnswerQuestion(botID: String, chatID: String, requestID: String, answers: [String: ThreadUserInputAnswer]) async throws
    func goatBotDismissQuestion(botID: String, chatID: String, requestID: String) async throws
    func goatBotMarkRead(botID: String, chatID: String, visitedAt: Date?) async throws
    func goatBotOpenChat(botID: String) async throws -> GoatBotChat
    func goatBotCloseChat(botID: String, chatID: String) async throws
    func goatBotReopenChat(botID: String, chatID: String?) async throws -> GoatBotChat
    func goatBotRenameChatTab(botID: String, chatID: String, title: String) async throws
    func goatBotDismissBriefing(botID: String, briefingID: String) async throws
    func goatBotMarkBriefingRead(botID: String, briefingID: String) async throws
    func goatBotSnoozeBriefingItem(botID: String, briefingID: String, causeKey: String, duration: GoatBotSnoozeDuration) async throws
    func goatBotMuteBriefingItem(botID: String, briefingID: String, causeKey: String) async throws
    func goatBotLoadHome(botID: String) async throws -> GoatBotHomeSnapshot
    func goatBotSetRoutineEnabled(botID: String, routineID: String, enabled: Bool) async throws -> GoatBotRoutine
    func goatBotRunRoutineNow(botID: String, routineID: String) async throws
    func goatBotUpsertCheckIn(botID: String, botThreadID: String, timeOfDay: String, weekdays: [Int]) async throws
    func goatBotDeleteRoutine(botID: String, routineID: String) async throws
    func goatBotUpdateModel(botID: String, chatID: String, configuration: ComposerConfiguration) async throws -> GoatBotModelState
    func goatBotLoadAvatar(environmentID: String, path: String) async throws -> Data
    func goatBotIsSyncing(machineID: String?) -> Bool
    func goatBotCreationHubTarget(machines: [MachineSummary], primaryMachineID: String?) -> BotHubTargetSnapshot
    func goatBotListProposals(botID: String) async throws -> [GoatBotProposal]
    func goatBotResolveProposal(botID: String, proposalID: String, accept: Bool) async throws -> GoatBotProposalResolution
    func goatBotListFiles(botID: String) async throws -> GoatBotFilesListing
    func goatBotReadFilePreview(botID: String, file: GoatBotArtifactFile) async throws -> GoatBotFilePreview
}

private func unattached(_ operation: String) -> GoatCoreError { .coreBindingNotAttached(operation: operation) }

public extension GoatBotClientCalls {
    func goatBotList() async throws -> [GoatBotFullBot] { throw unattached("listBots") }
    func goatBotLoadChat(botID: String, chatID: String) async throws -> GoatBotChatSnapshot { throw unattached("loadChat") }
    func goatBotSavedChat(botID: String, chatID: String) async -> GoatBotChatSnapshot? { nil }
    func goatBotLoadOlderChat(botID: String, chatID: String, before: UInt64) async throws -> GoatBotChatSnapshot {
        GoatBotChatSnapshot(botID: botID, chatID: chatID, rows: [], hasMoreHistory: false, oldestSeq: nil)
    }
    func goatBotLoadOlderChat(botID: String, chatID: String, before: UInt64, limit: Int) async throws -> GoatBotChatSnapshot {
        try await goatBotLoadOlderChat(botID: botID, chatID: chatID, before: before)
    }
    func goatBotChatEvents(botID: String, chatID: String) -> AsyncThrowingStream<GoatBotStreamEvent, any Error> {
        AsyncThrowingStream { $0.finish(throwing: unattached("chatEvents")) }
    }
    func goatBotSend(botID: String, chatID: String, text: String, attachments: [ComposerAttachmentItem], clientKey: String) async throws {
        throw unattached("send")
    }
    func goatBotSend(botID: String, chatID: String, text: String, attachments: [ComposerAttachmentItem], clientKey: String, mode: String?) async throws {
        try await goatBotSend(botID: botID, chatID: chatID, text: text, attachments: attachments, clientKey: clientKey)
    }
    func goatBotSend(
        botID: String, chatID: String, text: String, attachments: [ComposerAttachmentItem], clientKey: String, mode: String?, quote: GoatQuotedMessage?
    ) async throws {
        try await goatBotSend(
            botID: botID, chatID: chatID, text: quote?.fallbackText(text) ?? text, attachments: attachments, clientKey: clientKey, mode: mode
        )
    }
    func goatBotCanReach(botID: String, chatID: String) async -> Bool { true }
    func goatBotConnectionID(botID: String, chatID: String) -> String? { nil }
    func goatBotSteerQueued(botID: String, chatID: String, inputID: String) async throws { throw unattached("steerQueued") }
    func goatBotCancelQueued(botID: String, chatID: String, inputID: String) async throws {
        throw unattached("cancelQueued")
    }
    func goatBotEditQueued(botID: String, chatID: String, inputID: String, text: String) async throws { throw unattached("editQueued") }
    func goatBotAnswerPersonRequest(
        botID: String, chatID: String, requestID: String, answer: GoatBotPersonAnswer
    ) async throws -> InboxHandoffHuman? {
        throw unattached("answerPersonRequest")
    }
    func goatBotStopTurn(botID: String, chatID: String) async throws { throw unattached("stopTurn") }
    func goatBotResetSession(botID: String, chatID: String) async throws { throw unattached("resetSession") }
    func goatBotResetMemory(botID: String) async throws { throw unattached("resetBotMemory") }
    func goatBotRespondToApproval(botID: String, chatID: String, requestID: String, decision: GoatBotApprovalDecision) async throws {
        throw unattached("respondToApproval")
    }
    func goatBotAnswerQuestion(botID: String, chatID: String, requestID: String, answers: [String: ThreadUserInputAnswer]) async throws {
        throw unattached("answerQuestion")
    }
    func goatBotDismissQuestion(botID: String, chatID: String, requestID: String) async throws {
        throw unattached("dismissQuestion")
    }
    func goatBotMarkRead(botID: String, chatID: String, visitedAt: Date?) async throws {}
    func goatBotOpenChat(botID: String) async throws -> GoatBotChat { throw unattached("openChat") }
    func goatBotCloseChat(botID: String, chatID: String) async throws { throw unattached("closeChat") }
    func goatBotReopenChat(botID: String, chatID: String?) async throws -> GoatBotChat { throw unattached("reopenChat") }
    func goatBotRenameChatTab(botID: String, chatID: String, title: String) async throws { throw unattached("renameChatTab") }
    func goatBotDismissBriefing(botID: String, briefingID: String) async throws { throw unattached("dismissBriefing") }
    func goatBotMarkBriefingRead(botID: String, briefingID: String) async throws { throw unattached("markBriefingRead") }
    func goatBotSnoozeBriefingItem(botID: String, briefingID: String, causeKey: String, duration: GoatBotSnoozeDuration) async throws {
        throw unattached("snoozeBriefingItem")
    }
    func goatBotMuteBriefingItem(botID: String, briefingID: String, causeKey: String) async throws { throw unattached("muteBriefingItem") }
    func goatBotLoadHome(botID: String) async throws -> GoatBotHomeSnapshot { throw unattached("loadHome") }
    func goatBotSetRoutineEnabled(botID: String, routineID: String, enabled: Bool) async throws -> GoatBotRoutine {
        throw unattached("setRoutineEnabled")
    }
    func goatBotRunRoutineNow(botID: String, routineID: String) async throws { throw unattached("runRoutineNow") }
    func goatBotUpsertCheckIn(botID: String, botThreadID: String, timeOfDay: String, weekdays: [Int]) async throws {
        throw unattached("upsertScheduledTask")
    }
    func goatBotDeleteRoutine(botID: String, routineID: String) async throws { throw unattached("deleteScheduledTask") }
    func goatBotUpdateModel(botID: String, chatID: String, configuration: ComposerConfiguration) async throws -> GoatBotModelState {
        throw unattached("updateModel")
    }
    func goatBotLoadAvatar(environmentID: String, path: String) async throws -> Data {
        throw unattached("loadBotAvatar")
    }
    func goatBotIsSyncing(machineID: String?) -> Bool { false }
    func goatBotCreationHubTarget(machines: [MachineSummary], primaryMachineID: String?) -> BotHubTargetSnapshot {
        let online = machines.filter { $0.status.countsAsOnline }.map {
            NewBotSheetModel.MachineChoice(id: $0.id, name: $0.name)
        }
        return BotHubTargetSnapshot(target: .standalone, allowedMachines: online)
    }
    func goatBotListProposals(botID: String) async throws -> [GoatBotProposal] { [] }
    func goatBotResolveProposal(botID: String, proposalID: String, accept: Bool) async throws -> GoatBotProposalResolution {
        throw unattached("resolveBotProposal")
    }
    func goatBotListFiles(botID: String) async throws -> GoatBotFilesListing {
        throw unattached("listBotArtifacts")
    }
    func goatBotReadFilePreview(botID: String, file: GoatBotArtifactFile) async throws -> GoatBotFilePreview {
        throw unattached("readBotArtifact")
    }
}

/// Stands in for a client that has no bot calls: every call takes the failing default.
private struct UnattachedGoatBotCalls: GoatBotClientCalls {}

/// The shipping GOAT Bot service: forwards to the workspace client's bot calls when it provides them, otherwise
/// fails closed and GoatBotChatView shows its standard failed state.
public struct ClientGoatBotFullService: GoatBotFullServicing {
    private let calls: any GoatBotClientCalls

    public init(client: any GoatCoreClientProtocol) {
        calls = (client as? any GoatBotClientCalls) ?? UnattachedGoatBotCalls()
    }

    init(calls: any GoatBotClientCalls) { self.calls = calls }

    public var focusSurface: (any ThreadFocusSurfaceClient)? { calls as? any ThreadFocusSurfaceClient }
    public func listBots() async throws -> [GoatBotFullBot] { try await calls.goatBotList() }
    public func savedChat(botID: String, chatID: String) async -> GoatBotChatSnapshot? {
        await calls.goatBotSavedChat(botID: botID, chatID: chatID)
    }
    public func loadChat(botID: String, chatID: String) async throws -> GoatBotChatSnapshot {
        try await calls.goatBotLoadChat(botID: botID, chatID: chatID)
    }
    public func loadOlderChat(botID: String, chatID: String, before: UInt64) async throws -> GoatBotChatSnapshot {
        try await calls.goatBotLoadOlderChat(botID: botID, chatID: chatID, before: before)
    }
    public func loadOlderChat(botID: String, chatID: String, before: UInt64, limit: Int) async throws -> GoatBotChatSnapshot {
        try await calls.goatBotLoadOlderChat(botID: botID, chatID: chatID, before: before, limit: limit)
    }
    public func chatEvents(botID: String, chatID: String) -> AsyncThrowingStream<GoatBotStreamEvent, any Error> {
        calls.goatBotChatEvents(botID: botID, chatID: chatID)
    }
    public func send(botID: String, chatID: String, text: String, attachments: [ComposerAttachmentItem], clientKey: String) async throws {
        try await calls.goatBotSend(botID: botID, chatID: chatID, text: text, attachments: attachments, clientKey: clientKey)
    }
    public func send(
        botID: String, chatID: String, text: String, attachments: [ComposerAttachmentItem], clientKey: String, mode: String?
    ) async throws {
        try await calls.goatBotSend(botID: botID, chatID: chatID, text: text, attachments: attachments, clientKey: clientKey, mode: mode)
    }
    public func send(
        botID: String, chatID: String, text: String, attachments: [ComposerAttachmentItem], clientKey: String, mode: String?, quote: GoatQuotedMessage?
    ) async throws {
        try await calls.goatBotSend(
            botID: botID, chatID: chatID, text: text, attachments: attachments, clientKey: clientKey, mode: mode, quote: quote
        )
    }
    public func canReach(botID: String, chatID: String) async -> Bool { await calls.goatBotCanReach(botID: botID, chatID: chatID) }
    public func connectionID(botID: String, chatID: String) -> String? { calls.goatBotConnectionID(botID: botID, chatID: chatID) }
    public func steerQueued(botID: String, chatID: String, inputID: String) async throws {
        try await calls.goatBotSteerQueued(botID: botID, chatID: chatID, inputID: inputID)
    }
    public func editQueued(botID: String, chatID: String, inputID: String, text: String) async throws {
        try await calls.goatBotEditQueued(botID: botID, chatID: chatID, inputID: inputID, text: text)
    }
    public func answerPersonRequest(
        botID: String, chatID: String, requestID: String, answer: GoatBotPersonAnswer
    ) async throws -> InboxHandoffHuman? {
        try await calls.goatBotAnswerPersonRequest(botID: botID, chatID: chatID, requestID: requestID, answer: answer)
    }
    public func cancelQueued(botID: String, chatID: String, inputID: String) async throws {
        try await calls.goatBotCancelQueued(botID: botID, chatID: chatID, inputID: inputID)
    }
    public func stopTurn(botID: String, chatID: String) async throws { try await calls.goatBotStopTurn(botID: botID, chatID: chatID) }
    public func resetSession(botID: String, chatID: String) async throws {
        try await calls.goatBotResetSession(botID: botID, chatID: chatID)
    }
    public func resetBotMemory(botID: String) async throws { try await calls.goatBotResetMemory(botID: botID) }
    public func respondToApproval(botID: String, chatID: String, requestID: String, decision: GoatBotApprovalDecision) async throws {
        try await calls.goatBotRespondToApproval(botID: botID, chatID: chatID, requestID: requestID, decision: decision)
    }
    public func answerQuestion(botID: String, chatID: String, requestID: String, answers: [String: ThreadUserInputAnswer]) async throws {
        try await calls.goatBotAnswerQuestion(botID: botID, chatID: chatID, requestID: requestID, answers: answers)
    }
    public func dismissQuestion(botID: String, chatID: String, requestID: String) async throws {
        try await calls.goatBotDismissQuestion(botID: botID, chatID: chatID, requestID: requestID)
    }
    public func markChatRead(botID: String, chatID: String, visitedAt: Date?) async throws {
        try await calls.goatBotMarkRead(botID: botID, chatID: chatID, visitedAt: visitedAt)
    }
    public func openChat(botID: String) async throws -> GoatBotChat { try await calls.goatBotOpenChat(botID: botID) }
    public func closeChat(botID: String, chatID: String) async throws { try await calls.goatBotCloseChat(botID: botID, chatID: chatID) }
    public func reopenChat(botID: String, chatID: String) async throws -> GoatBotChat {
        try await calls.goatBotReopenChat(botID: botID, chatID: chatID)
    }
    public func renameChatTab(botID: String, chatID: String, title: String) async throws {
        try await calls.goatBotRenameChatTab(botID: botID, chatID: chatID, title: title)
    }
    public func dismissBriefing(botID: String, briefingID: String) async throws {
        try await calls.goatBotDismissBriefing(botID: botID, briefingID: briefingID)
    }
    public func markBriefingRead(botID: String, briefingID: String) async throws {
        try await calls.goatBotMarkBriefingRead(botID: botID, briefingID: briefingID)
    }
    public func snoozeBriefingItem(botID: String, briefingID: String, causeKey: String, duration: GoatBotSnoozeDuration) async throws {
        try await calls.goatBotSnoozeBriefingItem(botID: botID, briefingID: briefingID, causeKey: causeKey, duration: duration)
    }
    public func muteBriefingItem(botID: String, briefingID: String, causeKey: String) async throws {
        try await calls.goatBotMuteBriefingItem(botID: botID, briefingID: briefingID, causeKey: causeKey)
    }
    public func loadHome(botID: String) async throws -> GoatBotHomeSnapshot { try await calls.goatBotLoadHome(botID: botID) }
    public func setRoutineEnabled(botID: String, routineID: String, enabled: Bool) async throws -> GoatBotRoutine {
        try await calls.goatBotSetRoutineEnabled(botID: botID, routineID: routineID, enabled: enabled)
    }
    public func runRoutineNow(botID: String, routineID: String) async throws {
        try await calls.goatBotRunRoutineNow(botID: botID, routineID: routineID)
    }
    public func upsertCheckIn(botID: String, botThreadID: String, timeOfDay: String, weekdays: [Int]) async throws {
        try await calls.goatBotUpsertCheckIn(botID: botID, botThreadID: botThreadID, timeOfDay: timeOfDay, weekdays: weekdays)
    }
    public func deleteRoutine(botID: String, routineID: String) async throws {
        try await calls.goatBotDeleteRoutine(botID: botID, routineID: routineID)
    }
    public func updateModel(botID: String, chatID: String, configuration: ComposerConfiguration) async throws -> GoatBotModelState {
        try await calls.goatBotUpdateModel(botID: botID, chatID: chatID, configuration: configuration)
    }
    public func listProposals(botID: String) async throws -> [GoatBotProposal] {
        try await calls.goatBotListProposals(botID: botID)
    }
    public func resolveProposal(botID: String, proposalID: String, accept: Bool) async throws -> GoatBotProposalResolution {
        try await calls.goatBotResolveProposal(botID: botID, proposalID: proposalID, accept: accept)
    }
    public func listBotFiles(botID: String) async throws -> GoatBotFilesListing {
        try await calls.goatBotListFiles(botID: botID)
    }
    public func readBotFilePreview(botID: String, file: GoatBotArtifactFile) async throws -> GoatBotFilePreview {
        try await calls.goatBotReadFilePreview(botID: botID, file: file)
    }
    public func isRosterSyncing(machineID: String?) async -> Bool {
        calls.goatBotIsSyncing(machineID: machineID)
    }
}

extension ClientGoatBotFullService: GoatBotChatTabRenaming {}
