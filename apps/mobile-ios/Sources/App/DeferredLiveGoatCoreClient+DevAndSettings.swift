import Foundation

/// Forwards Settings host, Background Work, Thread Agents, Files read-scope, Terminal Launcher,
/// Side Chat, and Thread Review/Git overloads through `DeferredLiveGoatCoreClient` so no live
/// `GoatCoreClientProtocol` method is dropped when `GoatAppBootstrap.coreClient` wraps `LiveGoatCoreClient`.
extension DeferredLiveGoatCoreClient {
    // MARK: - Host Notification Settings & Thread Server Settings

    func loadHostNotificationSettings(environmentID: String) async throws -> HostNotificationSettingsSnapshot {
        try await resolveForPenPairing().loadHostNotificationSettings(environmentID: environmentID)
    }

    func updateHostNotificationSettings(
        environmentID: String,
        settings: HostNotificationSettings
    ) async throws -> HostNotificationSettings {
        try await resolveForPenPairing().updateHostNotificationSettings(environmentID: environmentID, settings: settings)
    }

    func loadThreadServerSettings(environmentID: String) async throws -> SettingsThreadServerSettings {
        try await resolveForPenPairing().loadThreadServerSettings(environmentID: environmentID)
    }

    func updateThreadServerSettings(
        environmentID: String,
        patch: SettingsThreadServerSettingsPatch
    ) async throws {
        try await resolveForPenPairing().updateThreadServerSettings(environmentID: environmentID, patch: patch)
    }

    // MARK: - Thread Background Work & Thread Agents

    func interruptThreadTurn(environmentID: String, threadID: String) async throws {
        try await resolveForPenPairing().interruptThreadTurn(environmentID: environmentID, threadID: threadID)
    }

    func subscribeThreadBackgroundWork(
        environmentID: String,
        threadID: String
    ) -> AsyncThrowingStream<ThreadBackgroundWork, any Error> {
        resolveForPenPairing().subscribeThreadBackgroundWork(environmentID: environmentID, threadID: threadID)
    }

    func subscribeThreadAgents(
        environmentID: String,
        threadID: String
    ) -> AsyncThrowingStream<ThreadAgentRoster, any Error> {
        resolveForPenPairing().subscribeThreadAgents(environmentID: environmentID, threadID: threadID)
    }

    func stopThreadAgent(environmentID: String, target: AgentStopTarget) async throws {
        try await resolveForPenPairing().stopThreadAgent(environmentID: environmentID, target: target)
    }

    func canStopThreadAgents(environmentID: String) async throws -> Bool {
        try await resolveForPenPairing().canStopThreadAgents(environmentID: environmentID)
    }

    // MARK: - Side Chat, Files Read Scope & Terminal Launcher

    func startSideChat(threadID: String, prompt: String) async throws -> ThreadSummary {
        try await resolveForPenPairing().startSideChat(threadID: threadID, prompt: prompt)
    }

    func canReadFiles(scope: FilesScope) async throws -> Bool {
        try await resolveForPenPairing().canReadFiles(scope: scope)
    }

    func loadTerminalLauncherSnapshot() async throws -> TerminalLauncherSnapshot {
        try await resolveForPenPairing().loadTerminalLauncherSnapshot()
    }

    func createTerminalBackingThread(_ request: CreateTerminalBackingThreadRequest) async throws -> String {
        try await resolveForPenPairing().createTerminalBackingThread(request)
    }

    func openTerminal(
        environmentID: String,
        threadID: String?,
        terminalID: String,
        cwd: String?,
        initialInput: String?
    ) async throws -> TerminalSnapshot {
        try await resolveForPenPairing().openTerminal(
            environmentID: environmentID,
            threadID: threadID,
            terminalID: terminalID,
            cwd: cwd,
            initialInput: initialInput
        )
    }

    // MARK: - Thread Review & Git Overloads

    func appendReviewCommentDraft(
        thread: GoatThreadRef,
        formattedComment: String,
        attachments: [ThreadReviewCommentImageAttachment]
    ) async throws {
        try await resolveForPenPairing().appendReviewCommentDraft(
            thread: thread,
            formattedComment: formattedComment,
            attachments: attachments
        )
    }

    func runThreadGitAction(
        thread: GoatThreadRef,
        input: ThreadGitActionRequest,
        onProgress: (@MainActor @Sendable (ThreadGitActionProgressEvent) -> Void)?
    ) async throws -> ThreadGitActionOutcome {
        try await resolveForPenPairing().runThreadGitAction(
            thread: thread,
            input: input,
            onProgress: onProgress
        )
    }

    func linkThreadPullRequest(thread: GoatThreadRef, reference: String) async throws -> ThreadGitStatusSnapshot {
        try await resolveForPenPairing().linkThreadPullRequest(thread: thread, reference: reference)
    }

    func unlinkThreadPullRequest(thread: GoatThreadRef, url: String) async throws -> ThreadGitStatusSnapshot {
        try await resolveForPenPairing().unlinkThreadPullRequest(thread: thread, url: url)
    }

    func setThreadPullRequestWatch(
        thread: GoatThreadRef,
        url: String,
        watching: Bool
    ) async throws -> ThreadGitStatusSnapshot {
        try await resolveForPenPairing().setThreadPullRequestWatch(thread: thread, url: url, watching: watching)
    }
}
