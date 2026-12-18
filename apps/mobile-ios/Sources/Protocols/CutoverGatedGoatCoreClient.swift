import Foundation

/// Client wrapper enforcing `BootstrapCutoverGate` before EVERY `GoatCoreClientProtocol` operation
/// so neither Pairing, Threads, Inbox, Bots, Thread Detail, nor Library can ever bypass incomplete
/// or failed Keychain cutover migration.
public final class CutoverGatedGoatCoreClient: GoatCoreClientProtocol, Sendable {
    private let underlying: any GoatCoreClientProtocol
    public let cutoverGate: BootstrapCutoverGate

    public init(underlying: any GoatCoreClientProtocol, cutoverGate: BootstrapCutoverGate) {
        self.underlying = underlying
        self.cutoverGate = cutoverGate
    }

    private func ensureCutoverAllowed(operation: String) async throws {
        let (bootstrapState, uiState) = await cutoverGate.awaitMigration(waitForUnlock: false)
        guard bootstrapState.allowsClientStartup else {
            switch uiState {
            case .waitingForDeviceUnlock:
                throw GoatCoreError.rpcFailure(
                    message: "Unlock your iPhone to complete Keychain cutover before \(operation)."
                )
            case .postponed(let report):
                throw GoatCoreError.rpcFailure(message: report.summaryText)
            case .failed(let message):
                throw GoatCoreError.rpcFailure(message: message)
            default:
                throw GoatCoreError.rpcFailure(
                    message: "Keychain cutover migration must complete before \(operation)."
                )
            }
        }
    }

    public func loadWorkspaceSnapshot() async throws -> WorkspaceSnapshot {
        try await ensureCutoverAllowed(operation: "loading workspace")
        return try await underlying.loadWorkspaceSnapshot()
    }

    public func selectMachine(id: String) async throws -> WorkspaceSnapshot {
        try await ensureCutoverAllowed(operation: "selecting machine")
        return try await underlying.selectMachine(id: id)
    }

    public func reconnectMachine(id: String) async throws -> MachineSummary {
        try await ensureCutoverAllowed(operation: "reconnecting machine")
        return try await underlying.reconnectMachine(id: id)
    }

    public func removeMachine(id: String) async throws -> WorkspaceSnapshot {
        try await ensureCutoverAllowed(operation: "removing machine")
        return try await underlying.removeMachine(id: id)
    }

    public func pairMachine(input: PairingMethodInput) async throws -> MachineSummary {
        try await ensureCutoverAllowed(operation: "pairing machine")
        return try await underlying.pairMachine(input: input)
    }

    public func launchBotPrompt(botID: String, prompt: String, modelID: String?) async throws -> ThreadSummary {
        try await ensureCutoverAllowed(operation: "launching bot prompt")
        return try await underlying.launchBotPrompt(botID: botID, prompt: prompt, modelID: modelID)
    }

    public func searchThreads(query: ThreadSearchQuery) async throws -> ThreadPageResult {
        try await ensureCutoverAllowed(operation: "searching threads")
        return try await underlying.searchThreads(query: query)
    }

    public func setThreadPinned(threadID: String, isPinned: Bool) async throws -> ThreadSummary {
        try await ensureCutoverAllowed(operation: "updating pin state")
        return try await underlying.setThreadPinned(threadID: threadID, isPinned: isPinned)
    }

    public func setThreadArchived(threadID: String, isArchived: Bool) async throws -> ThreadSummary {
        try await ensureCutoverAllowed(operation: "updating archive state")
        return try await underlying.setThreadArchived(threadID: threadID, isArchived: isArchived)
    }

    public func resolveDecision(decisionID: String, action: InboxDecisionAction) async throws {
        try await ensureCutoverAllowed(operation: "resolving decision")
        try await underlying.resolveDecision(decisionID: decisionID, action: action)
    }

    public func answerDecision(decisionID: String, answer: String) async throws {
        try await ensureCutoverAllowed(operation: "answering decision")
        try await underlying.answerDecision(decisionID: decisionID, answer: answer)
    }

    public func snoozeInboxItem(itemID: String, durationLabel: String) async throws {
        try await ensureCutoverAllowed(operation: "snoozing inbox item")
        try await underlying.snoozeInboxItem(itemID: itemID, durationLabel: durationLabel)
    }

    public func unsnoozeInboxItem(itemID: String) async throws {
        try await ensureCutoverAllowed(operation: "unsnoozing inbox item")
        try await underlying.unsnoozeInboxItem(itemID: itemID)
    }

    public func markInboxItemRead(itemID: String) async throws {
        try await ensureCutoverAllowed(operation: "marking inbox item read")
        try await underlying.markInboxItemRead(itemID: itemID)
    }

    public func markAllInboxRead() async throws {
        try await ensureCutoverAllowed(operation: "marking all inbox items read")
        try await underlying.markAllInboxRead()
    }

    public func loadThreadDetail(threadID: String, machineID: String?) async throws -> ThreadDetailSnapshot {
        try await ensureCutoverAllowed(operation: "loading thread detail")
        return try await underlying.loadThreadDetail(threadID: threadID, machineID: machineID)
    }

    public func sendMessage(
        threadID: String,
        text: String,
        attachments: [ComposerAttachmentItem],
        configuration: ComposerConfiguration?
    ) async throws -> ThreadMessageItem {
        try await ensureCutoverAllowed(operation: "sending message")
        return try await underlying.sendMessage(
            threadID: threadID,
            text: text,
            attachments: attachments,
            configuration: configuration
        )
    }

    public func stopThreadRun(threadID: String) async throws -> ThreadDetailSnapshot {
        try await ensureCutoverAllowed(operation: "stopping run")
        return try await underlying.stopThreadRun(threadID: threadID)
    }

    public func updateComposerConfiguration(
        threadID: String,
        configuration: ComposerConfiguration
    ) async throws -> ComposerConfiguration {
        try await ensureCutoverAllowed(operation: "updating composer settings")
        return try await underlying.updateComposerConfiguration(threadID: threadID, configuration: configuration)
    }

    public func queueOutboxMessage(
        threadID: String,
        text: String,
        attachments: [ComposerAttachmentItem]
    ) async throws -> OutboxMessageEntry {
        try await ensureCutoverAllowed(operation: "queueing message")
        return try await underlying.queueOutboxMessage(threadID: threadID, text: text, attachments: attachments)
    }

    public func retryOutboxMessage(entryID: String) async throws -> ThreadMessageItem {
        try await ensureCutoverAllowed(operation: "retrying queued message")
        return try await underlying.retryOutboxMessage(entryID: entryID)
    }

    public func cancelOutboxMessage(entryID: String) async throws {
        try await ensureCutoverAllowed(operation: "cancelling queued message")
        try await underlying.cancelOutboxMessage(entryID: entryID)
    }

    public func loadLibrarySettings(identity: GoatAppIdentity) async throws -> LibrarySettingsSnapshot {
        try await ensureCutoverAllowed(operation: "loading library settings")
        return try await underlying.loadLibrarySettings(identity: identity)
    }

    public func updateNotificationPrivacy(_ mode: NotificationPrivacyMode) async throws -> NotificationPrivacyMode {
        try await ensureCutoverAllowed(operation: "updating notification privacy")
        return try await underlying.updateNotificationPrivacy(mode)
    }

    public func updateAppearancePreference(_ preference: AppearancePreference) async throws -> AppearancePreference {
        try await ensureCutoverAllowed(operation: "updating appearance")
        return try await underlying.updateAppearancePreference(preference)
    }

    public func clearVolatileCache() async throws -> StorageCacheBreakdown {
        try await ensureCutoverAllowed(operation: "clearing volatile cache")
        return try await underlying.clearVolatileCache()
    }
}
