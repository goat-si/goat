import Foundation

/// Strictly typed async protocol seam decoupling SwiftUI views/ViewModels from `M1-INT` UniFFI bindings
/// (`WorkspaceStoreHandle`, `ConnectionSupervisorHandle`, `ThreadSessionHandle`, `ComposerOutboxHandle`)
/// and `M2-A` `GoatMobileKit`.
public protocol GoatCoreClientProtocol: Sendable {
    // Workspace & Connections
    func loadWorkspaceSnapshot() async throws -> WorkspaceSnapshot
    func selectMachine(id: String) async throws -> WorkspaceSnapshot
    func reconnectMachine(id: String) async throws -> MachineSummary
    func removeMachine(id: String) async throws -> WorkspaceSnapshot
    func pairMachine(input: PairingMethodInput) async throws -> MachineSummary

    // Bots
    func launchBotPrompt(botID: String, prompt: String, modelID: String?) async throws -> ThreadSummary

    // Threads (FTS search, filters, pin/archive/unarchive, keyset pagination)
    func searchThreads(query: ThreadSearchQuery) async throws -> ThreadPageResult
    func setThreadPinned(threadID: String, isPinned: Bool) async throws -> ThreadSummary
    func setThreadArchived(threadID: String, isArchived: Bool) async throws -> ThreadSummary

    // Priority Inbox
    func resolveDecision(decisionID: String, action: InboxDecisionAction) async throws
    func answerDecision(decisionID: String, answer: String) async throws
    func snoozeInboxItem(itemID: String, durationLabel: String) async throws
    func unsnoozeInboxItem(itemID: String) async throws
    func markInboxItemRead(itemID: String) async throws
    func markAllInboxRead() async throws

    // Thread Detail & Composer
    func loadThreadDetail(threadID: String, machineID: String?) async throws -> ThreadDetailSnapshot
    func sendMessage(
        threadID: String,
        text: String,
        attachments: [ComposerAttachmentItem],
        configuration: ComposerConfiguration?
    ) async throws -> ThreadMessageItem
    func stopThreadRun(threadID: String) async throws -> ThreadDetailSnapshot
    func updateComposerConfiguration(threadID: String, configuration: ComposerConfiguration) async throws -> ComposerConfiguration
    func queueOutboxMessage(
        threadID: String,
        text: String,
        attachments: [ComposerAttachmentItem]
    ) async throws -> OutboxMessageEntry
    func retryOutboxMessage(entryID: String) async throws -> ThreadMessageItem
    func cancelOutboxMessage(entryID: String) async throws

    // Library & Settings
    func loadLibrarySettings(identity: GoatAppIdentity) async throws -> LibrarySettingsSnapshot
    func updateNotificationPrivacy(_ mode: NotificationPrivacyMode) async throws -> NotificationPrivacyMode
    func updateAppearancePreference(_ preference: AppearancePreference) async throws -> AppearancePreference
    func clearVolatileCache() async throws -> StorageCacheBreakdown
}

public extension GoatCoreClientProtocol {
    /// Convenience overload matching M2-B signature for plain-text sends.
    func sendMessage(threadID: String, text: String) async throws -> ThreadMessageItem {
        try await sendMessage(threadID: threadID, text: text, attachments: [], configuration: nil)
    }

    /// Convenience overload matching M2-B signature when machine scope is implicit.
    func loadThreadDetail(threadID: String) async throws -> ThreadDetailSnapshot {
        try await loadThreadDetail(threadID: threadID, machineID: nil)
    }
}

/// Honest production default used before `M1-INT` UniFFI + `M2-A` `GoatMobileKit` are linked into the app target.
/// Never fakes success: every operation throws `GoatCoreError.coreBindingNotAttached`.
public struct UnconfiguredGoatCoreClient: GoatCoreClientProtocol {
    public init() {}

    public func loadWorkspaceSnapshot() async throws -> WorkspaceSnapshot {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadWorkspaceSnapshot")
    }

    public func selectMachine(id: String) async throws -> WorkspaceSnapshot {
        throw GoatCoreError.coreBindingNotAttached(operation: "selectMachine(\(id))")
    }

    public func reconnectMachine(id: String) async throws -> MachineSummary {
        throw GoatCoreError.coreBindingNotAttached(operation: "reconnectMachine(\(id))")
    }

    public func removeMachine(id: String) async throws -> WorkspaceSnapshot {
        throw GoatCoreError.coreBindingNotAttached(operation: "removeMachine(\(id))")
    }

    public func pairMachine(input: PairingMethodInput) async throws -> MachineSummary {
        throw GoatCoreError.coreBindingNotAttached(operation: "pairMachine")
    }

    public func launchBotPrompt(botID: String, prompt: String, modelID: String?) async throws -> ThreadSummary {
        throw GoatCoreError.coreBindingNotAttached(operation: "launchBotPrompt(\(botID))")
    }

    public func searchThreads(query: ThreadSearchQuery) async throws -> ThreadPageResult {
        throw GoatCoreError.coreBindingNotAttached(operation: "searchThreads")
    }

    public func setThreadPinned(threadID: String, isPinned: Bool) async throws -> ThreadSummary {
        throw GoatCoreError.coreBindingNotAttached(operation: "setThreadPinned(\(threadID))")
    }

    public func setThreadArchived(threadID: String, isArchived: Bool) async throws -> ThreadSummary {
        throw GoatCoreError.coreBindingNotAttached(operation: "setThreadArchived(\(threadID))")
    }

    public func resolveDecision(decisionID: String, action: InboxDecisionAction) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "resolveDecision(\(decisionID), \(action.rawValue))")
    }

    public func answerDecision(decisionID: String, answer: String) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "answerDecision(\(decisionID))")
    }

    public func snoozeInboxItem(itemID: String, durationLabel: String) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "snoozeInboxItem(\(itemID))")
    }

    public func unsnoozeInboxItem(itemID: String) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "unsnoozeInboxItem(\(itemID))")
    }

    public func markInboxItemRead(itemID: String) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "markInboxItemRead(\(itemID))")
    }

    public func markAllInboxRead() async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "markAllInboxRead")
    }

    public func loadThreadDetail(threadID: String, machineID: String?) async throws -> ThreadDetailSnapshot {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadThreadDetail(\(threadID))")
    }

    public func sendMessage(
        threadID: String,
        text: String,
        attachments: [ComposerAttachmentItem],
        configuration: ComposerConfiguration?
    ) async throws -> ThreadMessageItem {
        throw GoatCoreError.coreBindingNotAttached(operation: "sendMessage(\(threadID))")
    }

    public func stopThreadRun(threadID: String) async throws -> ThreadDetailSnapshot {
        throw GoatCoreError.coreBindingNotAttached(operation: "stopThreadRun(\(threadID))")
    }

    public func updateComposerConfiguration(
        threadID: String,
        configuration: ComposerConfiguration
    ) async throws -> ComposerConfiguration {
        throw GoatCoreError.coreBindingNotAttached(operation: "updateComposerConfiguration(\(threadID))")
    }

    public func queueOutboxMessage(
        threadID: String,
        text: String,
        attachments: [ComposerAttachmentItem]
    ) async throws -> OutboxMessageEntry {
        throw GoatCoreError.coreBindingNotAttached(operation: "queueOutboxMessage(\(threadID))")
    }

    public func retryOutboxMessage(entryID: String) async throws -> ThreadMessageItem {
        throw GoatCoreError.coreBindingNotAttached(operation: "retryOutboxMessage(\(entryID))")
    }

    public func cancelOutboxMessage(entryID: String) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "cancelOutboxMessage(\(entryID))")
    }

    public func loadLibrarySettings(identity: GoatAppIdentity) async throws -> LibrarySettingsSnapshot {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadLibrarySettings")
    }

    public func updateNotificationPrivacy(_ mode: NotificationPrivacyMode) async throws -> NotificationPrivacyMode {
        throw GoatCoreError.coreBindingNotAttached(operation: "updateNotificationPrivacy")
    }

    public func updateAppearancePreference(_ preference: AppearancePreference) async throws -> AppearancePreference {
        throw GoatCoreError.coreBindingNotAttached(operation: "updateAppearancePreference")
    }

    public func clearVolatileCache() async throws -> StorageCacheBreakdown {
        throw GoatCoreError.coreBindingNotAttached(operation: "clearVolatileCache")
    }
}
