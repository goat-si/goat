import Foundation

/// Single-source forwarding protocol shared by `CutoverGatedGoatCoreClient` and `DeferredLiveGoatCoreClient`
/// so all `GoatCoreClientProtocol`, `GoatCoreNewTaskFleetClient`, `PullRequestRoutingVerifying`, and
/// `GoatArtifactsClientProtocol` operations forward through one compact witness table without per-domain
/// wrapper duplication (`MIG-01` / `#6844`).
public protocol GoatCoreClientForwarding:
    GoatCoreClientProtocol,
    GoatCoreNewTaskFleetClient,
    PullRequestRoutingVerifying,
    GoatArtifactsClientProtocol
{
    /// Resolves the wrapped client for an asynchronous operation (e.g. after confirming cutover or lazily booting).
    func forwardingTarget(operation: String) async throws -> any GoatCoreClientProtocol
    /// Returns the already-ready wrapped client for synchronous capability checks without side effects or lazy init.
    var readyForwardingTarget: (any GoatCoreClientProtocol)? { get }
}

/// Client wrapper enforcing `BootstrapCutoverGate` before EVERY `GoatCoreClientProtocol` operation
/// so neither Pairing, Threads, Inbox, Bots, Thread Detail, nor Library can ever bypass incomplete
/// or failed Keychain cutover migration.
public final class CutoverGatedGoatCoreClient: GoatCoreClientForwarding, Sendable {
    let underlying: any GoatCoreClientProtocol
    public let cutoverGate: BootstrapCutoverGate
    let mobileAccount = MobileAccountSlot()

    public init(underlying: any GoatCoreClientProtocol, cutoverGate: BootstrapCutoverGate) {
        self.underlying = underlying
        self.cutoverGate = cutoverGate
    }

    public var readyForwardingTarget: (any GoatCoreClientProtocol)? {
        cutoverGate.allowsClientStartupSync ? underlying : nil
    }

    public func forwardingTarget(operation: String) async throws -> any GoatCoreClientProtocol {
        try await ensureCutoverAllowed(operation: operation)
        return underlying
    }

    /// Runs `body` on the wrapped client once the cutover gate allows `operation`, so a feature's own
    /// client protocol (for example the Threads tab's `ThreadListActionsClient`) forwards through the gate.
    public func gated<T: Sendable>(
        _ operation: String,
        _ body: @Sendable (any GoatCoreClientProtocol) async throws -> T
    ) async throws -> T {
        try await ensureCutoverAllowed(operation: operation)
        return try await body(underlying)
    }

    public var projectsManagerClient: (any ProjectsManagerClient)? {
        guard cutoverGate.allowsClientStartupSync else { return nil }
        return CutoverGatedProjectsManagerClient(gatedClient: self)
    }

    func ensureCutoverAllowed(operation: String) async throws {
        let (bootstrapState, uiState) = await cutoverGate.awaitMigration(waitForUnlock: false)
        guard bootstrapState.allowsClientStartup else {
            switch uiState {
            case .waitingForDeviceUnlock:
                throw GoatCoreError.rpcFailure(message: Self.gateMessage(
                    "Unlock your iPhone to complete Keychain cutover before \(operation).",
                    "Unlock your iPhone to complete Keychain cutover migration."
                ))
            case .postponed(let report):
                throw GoatCoreError.rpcFailure(message: report.summaryText)
            case .failed(let message):
                throw GoatCoreError.rpcFailure(message: message)
            default:
                throw GoatCoreError.rpcFailure(message: Self.gateMessage(
                    "Keychain cutover migration must complete before \(operation).",
                    "Keychain cutover migration must complete before connecting."
                ))
            }
        }
    }

    /// Only the English text names the operation, which is an English phrase in the code.
    private static func gateMessage(_ english: String, _ translated: GoatL10nSourceText) -> String {
        GoatSupportedLocale.resolve(from: GoatL10n.activeLocale) == .en ? english : GoatL10n.sourceText(translated)
    }
}

/// Cutover-gated wrapper for `ProjectsManagerClient` so Add/Manage Project calls never resolve
/// `underlying.projectsManagerClient` or open SQLite before Keychain cutover completes.
private final class CutoverGatedProjectsManagerClient: ProjectsManagerClient, Sendable {
    private let gatedClient: CutoverGatedGoatCoreClient

    init(gatedClient: CutoverGatedGoatCoreClient) {
        self.gatedClient = gatedClient
    }

    private func requireUnderlying(_ operation: String) async throws -> any ProjectsManagerClient {
        try await gatedClient.ensureCutoverAllowed(operation: operation)
        let resolved: (any ProjectsManagerClient)?
        if let deferred = gatedClient.underlying as? DeferredLiveGoatCoreClient {
            resolved = deferred.resolveProjectsManagerClientPostCutover()
        } else {
            resolved = gatedClient.underlying.projectsManagerClient
        }
        guard let inner = resolved else {
            throw GoatCoreError.coreBindingNotAttached(operation: operation)
        }
        return inner
    }

    func loadProjects() async throws -> [ManagedProjectGroup] { try await requireUnderlying("loadProjects").loadProjects() }
    func loadEnvironments() async throws -> [AddProjectEnvironment] { try await requireUnderlying("loadEnvironments").loadEnvironments() }
    func setPinned(groupID: String, pinned: Bool) async throws { try await requireUnderlying("setPinned").setPinned(groupID: groupID, pinned: pinned) }
    func setArchived(groupID: String, archived: Bool) async throws { try await requireUnderlying("setArchived").setArchived(groupID: groupID, archived: archived) }
    func rename(groupID: String, title: String) async throws { try await requireUnderlying("rename").rename(groupID: groupID, title: title) }
    func remove(groupID: String) async throws { try await requireUnderlying("remove").remove(groupID: groupID) }
    func removeMembers(groupID: String, members: [ManagedProjectMember]) async throws { try await requireUnderlying("removeMembers").removeMembers(groupID: groupID, members: members) }
    func setThreadEnvMode(groupID: String, mode: ProjectThreadEnvMode) async throws { try await requireUnderlying("setThreadEnvMode").setThreadEnvMode(groupID: groupID, mode: mode) }
    func setSubmoduleMode(groupID: String, mode: ProjectWorktreeSubmoduleMode) async throws { try await requireUnderlying("setSubmoduleMode").setSubmoduleMode(groupID: groupID, mode: mode) }
    func addLocalProject(environmentID: String, path: String) async throws -> ManagedProjectGroup { try await requireUnderlying("addLocalProject").addLocalProject(environmentID: environmentID, path: path) }
    func createNewProject(environmentID: String, name: String) async throws -> NewProjectCreation { try await requireUnderlying("createNewProject").createNewProject(environmentID: environmentID, name: name) }
    func newProjectPublishTargets(environmentID: String) async throws -> [NewProjectPublishTarget] { try await requireUnderlying("newProjectPublishTargets").newProjectPublishTargets(environmentID: environmentID) }
    func publishRepository(environmentID: String, cwd: String, providerID: String, repository: String) async throws { try await requireUnderlying("publishRepository").publishRepository(environmentID: environmentID, cwd: cwd, providerID: providerID, repository: repository) }
    func waitForProject(environmentID: String, projectID: String, timeoutMs: Int) async -> ManagedProjectGroup? { guard let inner = try? await requireUnderlying("waitForProject") else { return nil }; return await inner.waitForProject(environmentID: environmentID, projectID: projectID, timeoutMs: timeoutMs) }
    func startProjectClone(environmentID: String, projectID: String, title: String, remoteURL: String, destinationPath: String) async throws -> String { try await requireUnderlying("startProjectClone").startProjectClone(environmentID: environmentID, projectID: projectID, title: title, remoteURL: remoteURL, destinationPath: destinationPath) }
    func lookupRepository(environmentID: String, providerID: String, query: String) async throws -> AddProjectRepositoryRef { try await requireUnderlying("lookupRepository").lookupRepository(environmentID: environmentID, providerID: providerID, query: query) }
    func cloneRepository(environmentID: String, remoteURL: String, destinationPath: String) async throws -> ManagedProjectGroup { try await requireUnderlying("cloneRepository").cloneRepository(environmentID: environmentID, remoteURL: remoteURL, destinationPath: destinationPath) }
}

extension GoatCoreClientForwarding {
    private func fleetClient(_ operation: String) async throws -> any GoatCoreNewTaskFleetClient {
        guard let fleet = try await forwardingTarget(operation: operation) as? any GoatCoreNewTaskFleetClient else {
            throw GoatCoreError.coreBindingNotAttached(operation: operation)
        }
        return fleet
    }

    private func forwardStream<Element: Sendable>(
        _ operation: String,
        _ makeStream: @escaping @Sendable (any GoatCoreClientProtocol) -> AsyncThrowingStream<Element, any Error>
    ) -> AsyncThrowingStream<Element, any Error> {
        AsyncThrowingStream(bufferingPolicy: .bufferingNewest(1)) { continuation in
            let task = Task {
                do {
                    let target = try await forwardingTarget(operation: operation)
                    for try await value in makeStream(target) { continuation.yield(value) }
                    continuation.finish()
                } catch { continuation.finish(throwing: error) }
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }

    // MARK: - Workspace, Threads, Dev Surfaces & Git
    public func loadWorkspaceSnapshot() async throws -> WorkspaceSnapshot { try await forwardingTarget(operation: "loading workspace").loadWorkspaceSnapshot() }
    public func selectMachine(id: String) async throws -> WorkspaceSnapshot { try await forwardingTarget(operation: "selecting machine").selectMachine(id: id) }
    public func reconnectMachine(id: String) async throws -> MachineSummary { try await forwardingTarget(operation: "reconnecting machine").reconnectMachine(id: id) }
    public func removeMachine(id: String) async throws -> WorkspaceSnapshot { try await forwardingTarget(operation: "removing machine").removeMachine(id: id) }
    public func pairMachine(input: PairingMethodInput) async throws -> MachineSummary { try await forwardingTarget(operation: "pairing machine").pairMachine(input: input) }
    public func launchBotPrompt(botID: String, prompt: String, modelID: String?) async throws -> ThreadSummary { try await forwardingTarget(operation: "launching bot prompt").launchBotPrompt(botID: botID, prompt: prompt, modelID: modelID) }
    public func searchThreads(query: ThreadSearchQuery) async throws -> ThreadPageResult { try await forwardingTarget(operation: "searching threads").searchThreads(query: query) }
    public func setThreadPinned(threadID: String, isPinned: Bool) async throws -> ThreadSummary { try await forwardingTarget(operation: "updating pin state").setThreadPinned(threadID: threadID, isPinned: isPinned) }
    public func setThreadArchived(threadID: String, isArchived: Bool) async throws -> ThreadSummary { try await forwardingTarget(operation: "updating archive state").setThreadArchived(threadID: threadID, isArchived: isArchived) }
    public func deleteThread(threadID: String) async throws { try await forwardingTarget(operation: "deleting thread").deleteThread(threadID: threadID) }
    public func resolveDecision(decisionID: String, action: InboxDecisionAction) async throws { try await forwardingTarget(operation: "resolving decision").resolveDecision(decisionID: decisionID, action: action) }
    public func answerDecision(decisionID: String, answer: String) async throws { try await forwardingTarget(operation: "answering decision").answerDecision(decisionID: decisionID, answer: answer) }
    public func answerDecision(decisionID: String, answers: [String: ThreadUserInputAnswer]) async throws { try await forwardingTarget(operation: "answering decision").answerDecision(decisionID: decisionID, answers: answers) }
    public func dismissDecisionQuestion(decisionID: String) async throws { try await forwardingTarget(operation: "dismissing question").dismissDecisionQuestion(decisionID: decisionID) }
    public func loadKeptItemOutput(threadID: String, itemID: String) async throws -> String { try await forwardingTarget(operation: "loading kept item").loadKeptItemOutput(threadID: threadID, itemID: itemID) }
    public func loadWorkspaceMedia(threadID: String, path: String) async throws -> URL { try await forwardingTarget(operation: "loading workspace media").loadWorkspaceMedia(threadID: threadID, path: path) }
    public var canLoadWorkspaceMedia: Bool { readyForwardingTarget?.canLoadWorkspaceMedia ?? false }
    public func loadThreadDetail(threadID: String, machineID: String?) async throws -> ThreadDetailSnapshot { try await forwardingTarget(operation: "loading thread detail").loadThreadDetail(threadID: threadID, machineID: machineID) }
    public func sendMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem], configuration: ComposerConfiguration?) async throws -> ThreadMessageItem { try await forwardingTarget(operation: "sending message").sendMessage(threadID: threadID, text: text, attachments: attachments, configuration: configuration) }
    public func stopThreadRun(threadID: String) async throws -> ThreadDetailSnapshot { try await forwardingTarget(operation: "stopping run").stopThreadRun(threadID: threadID) }
    public func dispatchMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem], configuration: ComposerConfiguration?, dispatchMode: ComposerDispatchMode) async throws -> ComposerDispatchResult { try await forwardingTarget(operation: "sending message").dispatchMessage(threadID: threadID, text: text, attachments: attachments, configuration: configuration, dispatchMode: dispatchMode) }
    public func dispatchMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem], configuration: ComposerConfiguration?, dispatchMode: ComposerDispatchMode, clientRequestID: String) async throws -> ComposerDispatchResult { try await forwardingTarget(operation: "sending message").dispatchMessage(threadID: threadID, text: text, attachments: attachments, configuration: configuration, dispatchMode: dispatchMode, clientRequestID: clientRequestID) }
    public func dispatchMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem], configuration: ComposerConfiguration?, dispatchMode: ComposerDispatchMode, clientRequestID: String, quote: GoatQuotedMessage?) async throws -> ComposerDispatchResult {
        // A wrapper that sends in its own way does so in the call without a quote.
        guard let quote else { return try await dispatchMessage(threadID: threadID, text: text, attachments: attachments, configuration: configuration, dispatchMode: dispatchMode, clientRequestID: clientRequestID) }
        return try await forwardingTarget(operation: "sending message").dispatchMessage(threadID: threadID, text: text, attachments: attachments, configuration: configuration, dispatchMode: dispatchMode, clientRequestID: clientRequestID, quote: quote)
    }
    public func resumeThread(threadID: String) async throws -> ThreadDetailSnapshot { try await forwardingTarget(operation: "resuming thread").resumeThread(threadID: threadID) }
    public func startSideChat(threadID: String, prompt: String) async throws -> ThreadSummary { try await forwardingTarget(operation: "starting a side chat").startSideChat(threadID: threadID, prompt: prompt) }
    public func resumableSideChat(threadID: String) async throws -> ThreadSummary? { try await forwardingTarget(operation: "opening a side chat").resumableSideChat(threadID: threadID) }
    public func subscribeSideChats(environmentID: String, threadID: String) -> AsyncThrowingStream<ThreadSideChats, any Error> { forwardStream("subscribing to side chats") { $0.subscribeSideChats(environmentID: environmentID, threadID: threadID) } }
    public func noteOpenedSideChat(_ thread: ThreadSummary) { readyForwardingTarget?.noteOpenedSideChat(thread) }
    public func updateComposerConfiguration(threadID: String, configuration: ComposerConfiguration) async throws -> ComposerConfiguration { try await forwardingTarget(operation: "updating composer settings").updateComposerConfiguration(threadID: threadID, configuration: configuration) }
    public func queueOutboxMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem]) async throws -> OutboxMessageEntry { try await forwardingTarget(operation: "queueing message").queueOutboxMessage(threadID: threadID, text: text, attachments: attachments) }
    public func queueOutboxMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem], quote: GoatQuotedMessage?) async throws -> OutboxMessageEntry {
        guard let quote else { return try await queueOutboxMessage(threadID: threadID, text: text, attachments: attachments) }
        return try await forwardingTarget(operation: "queueing message").queueOutboxMessage(threadID: threadID, text: text, attachments: attachments, quote: quote)
    }
    public func retryOutboxMessage(entryID: String) async throws -> ThreadMessageItem { try await forwardingTarget(operation: "retrying queued message").retryOutboxMessage(entryID: entryID) }
    public func cancelOutboxMessage(entryID: String) async throws { try await forwardingTarget(operation: "cancelling queued message").cancelOutboxMessage(entryID: entryID) }
    public func loadLibrarySettings(identity: GoatAppIdentity) async throws -> LibrarySettingsSnapshot { try await forwardingTarget(operation: "loading library settings").loadLibrarySettings(identity: identity) }
    public func updateNotificationPrivacy(_ mode: NotificationPrivacyMode) async throws -> NotificationPrivacyMode { try await forwardingTarget(operation: "updating notification privacy").updateNotificationPrivacy(mode) }
    public func updateAppearancePreference(_ preference: AppearancePreference) async throws -> AppearancePreference { try await forwardingTarget(operation: "updating appearance").updateAppearancePreference(preference) }
    public func clearVolatileCache() async throws -> StorageCacheBreakdown { try await forwardingTarget(operation: "clearing volatile cache").clearVolatileCache() }
    public func loadDiffSnapshot(threadID: String?, scope: DiffScope) async throws -> DiffSnapshot { try await forwardingTarget(operation: "loading diff snapshot").loadDiffSnapshot(threadID: threadID, scope: scope) }
    public func loadDiffFile(threadID: String?, scope: DiffScope, path: String) async throws -> DiffFileDetail { try await forwardingTarget(operation: "loading file diff").loadDiffFile(threadID: threadID, scope: scope, path: path) }
    public func toggleDiffFileReviewed(threadID: String?, scope: DiffScope, path: String) async throws -> Bool { try await forwardingTarget(operation: "updating diff review state").toggleDiffFileReviewed(threadID: threadID, scope: scope, path: path) }
    public func loadDiffReviewComments(threadID: String?, path: String) async throws -> [PrReviewCommentItem] { try await forwardingTarget(operation: "loading diff review comments").loadDiffReviewComments(threadID: threadID, path: path) }
    public func loadFilesSnapshot(threadID: String?, dirPath: String) async throws -> FilesSnapshot { try await forwardingTarget(operation: "browsing workspace files").loadFilesSnapshot(threadID: threadID, dirPath: dirPath) }
    public func setDirectoryExpanded(threadID: String?, dirPath: String, expanded: Bool) async throws -> FilesSnapshot { try await forwardingTarget(operation: "expanding directory").setDirectoryExpanded(threadID: threadID, dirPath: dirPath, expanded: expanded) }
    public func loadFilePreview(threadID: String?, path: String, startLine: Int, endLine: Int) async throws -> FilePreviewResult { try await forwardingTarget(operation: "previewing file").loadFilePreview(threadID: threadID, path: path, startLine: startLine, endLine: endLine) }
    public func searchFiles(threadID: String?, query: String, limit: Int) async throws -> [FileSearchMatchItem] { try await forwardingTarget(operation: "searching files").searchFiles(threadID: threadID, query: query, limit: limit) }
    public func invalidateFilePath(threadID: String?, path: String) async throws -> FilesSnapshot { try await forwardingTarget(operation: "refreshing files").invalidateFilePath(threadID: threadID, path: path) }
    public func createDirectory(scope: FilesScope, path: String) async throws { try await forwardingTarget(operation: "creating a directory").createDirectory(scope: scope, path: path) }
    public func loadFileContent(scope: FilesScope, path: String) async throws -> GoatFileContent { try await forwardingTarget(operation: "reading a file").loadFileContent(scope: scope, path: path) }
    public func fileAssetURL(scope: FilesScope, path: String) async throws -> URL { try await forwardingTarget(operation: "loading a file asset").fileAssetURL(scope: scope, path: path) }
    public func fileKind(scope: FilesScope, path: String) async throws -> FileEntryKind { try await forwardingTarget(operation: "checking a file").fileKind(scope: scope, path: path) }
    public func canWriteFiles(scope: FilesScope) async throws -> Bool { try await forwardingTarget(operation: "checking file permissions").canWriteFiles(scope: scope) }
    public func canReadFiles(scope: FilesScope) async throws -> Bool { try await forwardingTarget(operation: "checking file permissions").canReadFiles(scope: scope) }
    public func loadFilesSnapshot(scope: FilesScope, dirPath: String) async throws -> FilesSnapshot { try await forwardingTarget(operation: "loading files").loadFilesSnapshot(scope: scope, dirPath: dirPath) }
    public func setDirectoryExpanded(scope: FilesScope, dirPath: String, expanded: Bool) async throws -> FilesSnapshot { try await forwardingTarget(operation: "expanding a folder").setDirectoryExpanded(scope: scope, dirPath: dirPath, expanded: expanded) }
    public func searchFiles(scope: FilesScope, query: String, limit: Int) async throws -> [FileSearchMatchItem] { try await forwardingTarget(operation: "searching files").searchFiles(scope: scope, query: query, limit: limit) }
    public func invalidateFilePath(scope: FilesScope, path: String) async throws -> FilesSnapshot { try await forwardingTarget(operation: "refreshing files").invalidateFilePath(scope: scope, path: path) }
    public func loadTerminalSnapshot(threadID: String?) async throws -> TerminalSnapshot { try await forwardingTarget(operation: "loading terminal sessions").loadTerminalSnapshot(threadID: threadID) }
    public func selectTerminalSession(sessionID: String) async throws -> TerminalSnapshot { try await forwardingTarget(operation: "selecting terminal session").selectTerminalSession(sessionID: sessionID) }
    public func createTerminalSession(threadID: String?, cwd: String?, title: String?) async throws -> TerminalSessionItem { try await forwardingTarget(operation: "creating terminal session").createTerminalSession(threadID: threadID, cwd: cwd, title: title) }
    public func sendTerminalInput(sessionID: String, input: String) async throws -> TerminalSessionItem { try await forwardingTarget(operation: "sending terminal input").sendTerminalInput(sessionID: sessionID, input: input) }
    public func clearTerminalScrollback(sessionID: String) async throws -> TerminalSessionItem { try await forwardingTarget(operation: "clearing terminal scrollback").clearTerminalScrollback(sessionID: sessionID) }
    public func reconnectTerminalSession(sessionID: String) async throws -> TerminalSessionItem { try await forwardingTarget(operation: "reconnecting terminal session").reconnectTerminalSession(sessionID: sessionID) }
    public func closeTerminalSession(sessionID: String) async throws -> TerminalSnapshot { try await forwardingTarget(operation: "closing terminal session").closeTerminalSession(sessionID: sessionID) }
    public func terminalAccess(environmentID: String) async throws -> TerminalAccess { try await forwardingTarget(operation: "checking terminal access").terminalAccess(environmentID: environmentID) }
    public func subscribeThreadAgents(environmentID: String, threadID: String) -> AsyncThrowingStream<ThreadAgentRoster, any Error> { forwardStream("subscribing to thread agents") { $0.subscribeThreadAgents(environmentID: environmentID, threadID: threadID) } }
    public func stopThreadAgent(environmentID: String, target: AgentStopTarget) async throws { try await forwardingTarget(operation: "stopping a thread agent").stopThreadAgent(environmentID: environmentID, target: target) }
    public func canStopThreadAgents(environmentID: String) async throws -> Bool { try await forwardingTarget(operation: "checking agent stop permission").canStopThreadAgents(environmentID: environmentID) }
    public func subscribeTerminalOutput(sessionID: String) async throws -> AsyncThrowingStream<Data, any Error> { try await forwardingTarget(operation: "subscribing to terminal output").subscribeTerminalOutput(sessionID: sessionID) }
    public func openTerminal(threadID: String?, terminalID: String) async throws -> TerminalSnapshot { try await forwardingTarget(operation: "opening terminal").openTerminal(threadID: threadID, terminalID: terminalID) }
    public func resizeTerminal(sessionID: String, cols: Int, rows: Int) async throws -> TerminalSessionItem { try await forwardingTarget(operation: "resizing terminal").resizeTerminal(sessionID: sessionID, cols: cols, rows: rows) }
    public func runTerminalProjectScript(threadID: String?, scriptID: String) async throws -> TerminalSnapshot { try await forwardingTarget(operation: "running terminal project script").runTerminalProjectScript(threadID: threadID, scriptID: scriptID) }
    public func loadTerminalLauncherSnapshot() async throws -> TerminalLauncherSnapshot { try await forwardingTarget(operation: "loading terminal launcher").loadTerminalLauncherSnapshot() }
    public func createTerminalBackingThread(_ request: CreateTerminalBackingThreadRequest) async throws -> String { try await forwardingTarget(operation: "creating backing thread for terminal").createTerminalBackingThread(request) }
    public func openTerminal(environmentID: String, threadID: String?, terminalID: String, cwd: String?, initialInput: String?) async throws -> TerminalSnapshot { try await forwardingTarget(operation: "opening terminal").openTerminal(environmentID: environmentID, threadID: threadID, terminalID: terminalID, cwd: cwd, initialInput: initialInput) }
    public func loadPullRequests(filter: PrFilter) async throws -> PrSnapshot { try await forwardingTarget(operation: "loading pull requests").loadPullRequests(filter: filter) }
    public func loadPullRequestDetail(prID: String) async throws -> PrDetailItem { try await forwardingTarget(operation: "loading pull request detail").loadPullRequestDetail(prID: prID) }
    public func setPullRequestWatched(prID: String, watched: Bool) async throws -> PrSummaryItem { try await forwardingTarget(operation: "updating pull request watch state").setPullRequestWatched(prID: prID, watched: watched) }
    public func performPullRequestAction(prID: String, action: PrActionKind) async throws -> PrDetailItem { try await forwardingTarget(operation: "performing pull request action").performPullRequestAction(prID: prID, action: action) }
    public func loadThreadReview(thread: GoatThreadRef) async throws -> ThreadReviewSnapshot { try await forwardingTarget(operation: "loading thread review").loadThreadReview(thread: thread) }
    public func appendReviewCommentDraft(thread: GoatThreadRef, formattedComment: String) async throws { try await forwardingTarget(operation: "saving review comment").appendReviewCommentDraft(thread: thread, formattedComment: formattedComment) }
    public func appendReviewCommentDraft(thread: GoatThreadRef, formattedComment: String, attachments: [ThreadReviewCommentImageAttachment]) async throws { try await forwardingTarget(operation: "saving review comment").appendReviewCommentDraft(thread: thread, formattedComment: formattedComment, attachments: attachments) }
    public func loadThreadGitStatus(thread: GoatThreadRef) async throws -> ThreadGitStatusSnapshot { try await forwardingTarget(operation: "loading git status").loadThreadGitStatus(thread: thread) }
    public func loadThreadGitBranches(thread: GoatThreadRef, cursor: String?) async throws -> ThreadGitBranchPage { try await forwardingTarget(operation: "loading git branches").loadThreadGitBranches(thread: thread, cursor: cursor) }
    public func runThreadGitAction(thread: GoatThreadRef, input: ThreadGitActionRequest) async throws -> ThreadGitActionOutcome { try await forwardingTarget(operation: "running git action").runThreadGitAction(thread: thread, input: input) }
    public func runThreadGitAction(thread: GoatThreadRef, input: ThreadGitActionRequest, onProgress: (@MainActor @Sendable (ThreadGitActionProgressEvent) -> Void)?) async throws -> ThreadGitActionOutcome { try await forwardingTarget(operation: "running git action").runThreadGitAction(thread: thread, input: input, onProgress: onProgress) }
    public func pullThreadGitBranch(thread: GoatThreadRef) async throws -> ThreadGitActionOutcome { try await forwardingTarget(operation: "pulling latest branch").pullThreadGitBranch(thread: thread) }
    public func createThreadGitBranch(thread: GoatThreadRef, branchName: String) async throws -> ThreadGitStatusSnapshot { try await forwardingTarget(operation: "creating branch").createThreadGitBranch(thread: thread, branchName: branchName) }
    public func checkoutThreadGitBranch(thread: GoatThreadRef, branchName: String) async throws -> ThreadGitStatusSnapshot { try await forwardingTarget(operation: "checking out branch").checkoutThreadGitBranch(thread: thread, branchName: branchName) }
    public func createThreadGitWorktree(thread: GoatThreadRef, input: ThreadGitCreateWorktreeInput) async throws -> ThreadGitStatusSnapshot { try await forwardingTarget(operation: "creating worktree").createThreadGitWorktree(thread: thread, input: input) }
    public func linkThreadPullRequest(thread: GoatThreadRef, reference: String) async throws -> ThreadGitStatusSnapshot { try await forwardingTarget(operation: "linking pull request").linkThreadPullRequest(thread: thread, reference: reference) }
    public func unlinkThreadPullRequest(thread: GoatThreadRef, url: String) async throws -> ThreadGitStatusSnapshot { try await forwardingTarget(operation: "unlinking pull request").unlinkThreadPullRequest(thread: thread, url: url) }
    public func setThreadPullRequestWatch(thread: GoatThreadRef, url: String, watching: Bool) async throws -> ThreadGitStatusSnapshot { try await forwardingTarget(operation: "updating pull request watch").setThreadPullRequestWatch(thread: thread, url: url, watching: watching) }
    public func loadThreadChrome(threadID: String) async throws -> ThreadChromeSnapshot { try await forwardingTarget(operation: "loading thread header").loadThreadChrome(threadID: threadID) }
    public func listArtifacts(machineID: String) async throws -> [ArtifactRecord] { try await GoatLibraryClientResolver.resolveArtifacts(try await forwardingTarget(operation: "listing artifacts")).listArtifacts(machineID: machineID) }
    public func getArtifact(machineID: String, artifactID: String) async throws -> ArtifactDetail { try await GoatLibraryClientResolver.resolveArtifacts(try await forwardingTarget(operation: "loading artifact")).getArtifact(machineID: machineID, artifactID: artifactID) }
    public func readArtifactText(machineID: String, artifactID: String, version: Int) async throws -> ArtifactText { try await GoatLibraryClientResolver.resolveArtifacts(try await forwardingTarget(operation: "reading artifact")).readArtifactText(machineID: machineID, artifactID: artifactID, version: version) }
    public func setArtifactPinned(machineID: String, artifactID: String, version: Int, pinned: Bool) async throws -> ArtifactDetail { try await GoatLibraryClientResolver.resolveArtifacts(try await forwardingTarget(operation: "updating artifact pin")).setArtifactPinned(machineID: machineID, artifactID: artifactID, version: version, pinned: pinned) }
    public func renameArtifact(machineID: String, artifactID: String, title: String) async throws -> ArtifactDetail { try await GoatLibraryClientResolver.resolveArtifacts(try await forwardingTarget(operation: "renaming artifact")).renameArtifact(machineID: machineID, artifactID: artifactID, title: title) }
    public func setArtifactStarred(machineID: String, artifactID: String, starred: Bool) async throws -> ArtifactDetail { try await GoatLibraryClientResolver.resolveArtifacts(try await forwardingTarget(operation: "updating artifact bookmark")).setArtifactStarred(machineID: machineID, artifactID: artifactID, starred: starred) }
    public func deleteArtifact(machineID: String, artifactID: String, expectedVersion: Int) async throws { try await GoatLibraryClientResolver.resolveArtifacts(try await forwardingTarget(operation: "deleting artifact")).deleteArtifact(machineID: machineID, artifactID: artifactID, expectedVersion: expectedVersion) }
    public func restoreArtifact(machineID: String, artifactID: String, version: Int, expectedVersion: Int) async throws -> ArtifactWrite { try await GoatLibraryClientResolver.resolveArtifacts(try await forwardingTarget(operation: "restoring artifact")).restoreArtifact(machineID: machineID, artifactID: artifactID, version: version, expectedVersion: expectedVersion) }

    // MARK: - Background Work
    public func subscribeThreadBackgroundWork(environmentID: String, threadID: String) -> AsyncThrowingStream<ThreadBackgroundWork, any Error> { forwardStream("subscribing to background work") { $0.subscribeThreadBackgroundWork(environmentID: environmentID, threadID: threadID) } }
    public func interruptThreadTurn(environmentID: String, threadID: String) async throws { try await forwardingTarget(operation: "stopping background work").interruptThreadTurn(environmentID: environmentID, threadID: threadID) }

    // MARK: - Bot Settings
    public func loadBotAlertSettings() async throws -> [SettingsBotAlertComputer] { try await forwardingTarget(operation: "loading bot alert settings").loadBotAlertSettings() }
    public func setBotAlertSettings(environmentID: String, choice: SettingsBotAlertChoice) async throws { try await forwardingTarget(operation: "updating bot alert settings").setBotAlertSettings(environmentID: environmentID, choice: choice) }
    public func loadBotSettingsHome() async throws -> SettingsBotHomeSnapshot { try await forwardingTarget(operation: "loading bot home settings").loadBotSettingsHome() }
    public func changeBotSettingsHome(environmentID: String) async throws { try await forwardingTarget(operation: "changing bot home").changeBotSettingsHome(environmentID: environmentID) }
    public func loadBotSettingsChannels() async throws -> SettingsBotChannelsSnapshot { try await forwardingTarget(operation: "loading bot channels").loadBotSettingsChannels() }
    public func loadBotSettingsConnectors() async throws -> SettingsBotConnectorsSnapshot { try await forwardingTarget(operation: "loading bot connectors").loadBotSettingsConnectors() }
    public func setBotSettingsConnectorEnabled(id: String, enabled: Bool) async throws { try await forwardingTarget(operation: "updating bot connector").setBotSettingsConnectorEnabled(id: id, enabled: enabled) }
    public func performBotChannelOperation(_ operation: SettingsBotChannelOperation) async throws -> SettingsBotChannelOperationResult { try await forwardingTarget(operation: "managing bot channels").performBotChannelOperation(operation) }
    public func performSettingsConnectorAction(_ action: SettingsConnectorAction) async throws -> URL? { try await forwardingTarget(operation: "managing connectors").performSettingsConnectorAction(action) }
    public func loadBotProfileSettings(environmentID: String) async throws -> SettingsBotProfileSnapshot { try await forwardingTarget(operation: "loading bot profile").loadBotProfileSettings(environmentID: environmentID) }
    public func renameBotProfile(environmentID: String, botID: String, name: String) async throws { try await forwardingTarget(operation: "renaming bot profile").renameBotProfile(environmentID: environmentID, botID: botID, name: name) }
    public func setBotProfileArchived(environmentID: String, botID: String, archived: Bool) async throws { try await forwardingTarget(operation: "changing bot archive status").setBotProfileArchived(environmentID: environmentID, botID: botID, archived: archived) }
    public func resetSettingsBotMemory(environmentID: String, botID: String) async throws { try await forwardingTarget(operation: "resetting bot memory").resetSettingsBotMemory(environmentID: environmentID, botID: botID) }
    public func resetSettingsBotSession(environmentID: String, threadID: String) async throws { try await forwardingTarget(operation: "resetting bot session").resetSettingsBotSession(environmentID: environmentID, threadID: threadID) }
    public func setSettingsBotMemoryIsolation(environmentID: String, botID: String, excluded: Bool) async throws { try await forwardingTarget(operation: "changing bot memory isolation").setSettingsBotMemoryIsolation(environmentID: environmentID, botID: botID, excluded: excluded) }
    public func uploadSettingsBotAvatar(environmentID: String, data: Data, mimeType: String) async throws -> String { try await forwardingTarget(operation: "uploading bot avatar").uploadSettingsBotAvatar(environmentID: environmentID, data: data, mimeType: mimeType) }
    public func updateSettingsBotProfile(environmentID: String, botID: String, name: String, avatarImageURL: String) async throws { try await forwardingTarget(operation: "updating bot profile").updateSettingsBotProfile(environmentID: environmentID, botID: botID, name: name, avatarImageURL: avatarImageURL) }
    public func generateSettingsBotAvatar(environmentID: String, prompt: String, model: String?) async throws -> SettingsBotAvatarCandidate { try await forwardingTarget(operation: "generating bot avatar").generateSettingsBotAvatar(environmentID: environmentID, prompt: prompt, model: model) }
    public func adoptSettingsBotAvatar(environmentID: String, mediaID: String) async throws -> String { try await forwardingTarget(operation: "adopting bot avatar").adoptSettingsBotAvatar(environmentID: environmentID, mediaID: mediaID) }
    public func loadSettingsBotModels(environmentID: String) async throws -> SettingsBotModelsSnapshot { try await forwardingTarget(operation: "loading bot model settings").loadSettingsBotModels(environmentID: environmentID) }
    public func setSettingsBotModel(environmentID: String, botID: String, selection: SettingsBotModelChoice) async throws { try await forwardingTarget(operation: "changing bot model").setSettingsBotModel(environmentID: environmentID, botID: botID, selection: selection) }
    public func setSettingsBotFallbacks(environmentID: String, botID: String, fallbacks: [SettingsBotFallback]) async throws { try await forwardingTarget(operation: "changing bot backup models").setSettingsBotFallbacks(environmentID: environmentID, botID: botID, fallbacks: fallbacks) }
    public func saveSettingsBotProfile(environmentID: String, botID: String, update: SettingsBotProfileUpdate) async throws { try await forwardingTarget(operation: "saving bot profile").saveSettingsBotProfile(environmentID: environmentID, botID: botID, update: update) }
    public func createBotProfile(_ request: NewBotRequest) async throws -> BotCreateResult { try await forwardingTarget(operation: "creating bot").createBotProfile(request) }
    public func loadSettingsBotProactive(environmentID: String) async throws -> SettingsBotProactiveSnapshot { try await forwardingTarget(operation: "loading proactive bot settings").loadSettingsBotProactive(environmentID: environmentID) }
    public func saveSettingsBotProactive(environmentID: String, settings: SettingsBotProactiveSettings) async throws { try await forwardingTarget(operation: "saving proactive bot settings").saveSettingsBotProactive(environmentID: environmentID, settings: settings) }
    public func runSettingsBotProactive(environmentID: String) async throws -> String { try await forwardingTarget(operation: "running proactive bot").runSettingsBotProactive(environmentID: environmentID) }
    public func setSettingsBotProactiveDiscordToken(environmentID: String, token: String?) async throws { try await forwardingTarget(operation: "updating proactive Discord token").setSettingsBotProactiveDiscordToken(environmentID: environmentID, token: token) }
    public func unmuteSettingsBotProactiveSource(environmentID: String, kind: String, sourceID: String) async throws { try await forwardingTarget(operation: "unmuting proactive source").unmuteSettingsBotProactiveSource(environmentID: environmentID, kind: kind, sourceID: sourceID) }
    public func setSettingsBotRouting(environmentID: String, update: SettingsBotRoutingUpdate) async throws { try await forwardingTarget(operation: "changing bot routing").setSettingsBotRouting(environmentID: environmentID, update: update) }
    public func loadSettingsBotAvatar(environmentID: String, path: String) async throws -> Data { try await forwardingTarget(operation: "loading bot avatar").loadSettingsBotAvatar(environmentID: environmentID, path: path) }

    // MARK: - Media Studio & Scheduled Tasks
    public func fetchMediaCapabilities(environmentId: String) async throws -> MediaCapabilitiesResponse { try await forwardingTarget(operation: "loading media capabilities").fetchMediaCapabilities(environmentId: environmentId) }
    public func fetchMediaLibrary(environmentId: String, query: MediaLibraryQuery) async throws -> MediaLibraryPage { try await forwardingTarget(operation: "loading media library").fetchMediaLibrary(environmentId: environmentId, query: query) }
    public func updateMediaLibraryItem(environmentId: String, itemId: String, saved: Bool) async throws -> MediaLibraryItem { try await forwardingTarget(operation: "updating media item").updateMediaLibraryItem(environmentId: environmentId, itemId: itemId, saved: saved) }
    public func deleteMediaLibraryItem(environmentId: String, itemId: String) async throws { try await forwardingTarget(operation: "deleting media item").deleteMediaLibraryItem(environmentId: environmentId, itemId: itemId) }
    public func generateMedia(environmentId: String, request: MediaGenerateRequest) async throws -> MediaGenerationResult { try await forwardingTarget(operation: "generating media").generateMedia(environmentId: environmentId, request: request) }
    public func uploadMediaInput(environmentId: String, data: Data, mimeType: String) async throws -> MediaInputUploadResult { try await forwardingTarget(operation: "uploading media reference").uploadMediaInput(environmentId: environmentId, data: data, mimeType: mimeType) }
    public func setMediaProviderEnabled(environmentId: String, provider: String, enabled: Bool) async throws -> MediaCapabilitiesResponse { try await forwardingTarget(operation: "updating media provider").setMediaProviderEnabled(environmentId: environmentId, provider: provider, enabled: enabled) }
    public func saveMediaProviderKey(environmentId: String, provider: String, apiKey: String) async throws -> MediaCapabilitiesResponse { try await forwardingTarget(operation: "saving media provider key").saveMediaProviderKey(environmentId: environmentId, provider: provider, apiKey: apiKey) }
    public func deleteMediaProviderKey(environmentId: String, provider: String) async throws -> MediaCapabilitiesResponse { try await forwardingTarget(operation: "removing media provider key").deleteMediaProviderKey(environmentId: environmentId, provider: provider) }
    public func resolveMediaFileURL(environmentId: String, path: String) async throws -> URL { try await forwardingTarget(operation: "loading media file").resolveMediaFileURL(environmentId: environmentId, path: path) }
    public func downloadMediaFile(environmentId: String, path: String, fileName: String?, mimeType: String?) async throws -> MediaDownloadedFile { try await forwardingTarget(operation: "downloading media file").downloadMediaFile(environmentId: environmentId, path: path, fileName: fileName, mimeType: mimeType) }
    public func loadScheduledTasks(environmentID: String) async throws -> GoatScheduledTasksResult { try await forwardingTarget(operation: "loading scheduled tasks").loadScheduledTasks(environmentID: environmentID) }
    public func setScheduledTaskEnabled(environmentID: String, taskID: String, enabled: Bool) async throws { try await forwardingTarget(operation: "updating scheduled task").setScheduledTaskEnabled(environmentID: environmentID, taskID: taskID, enabled: enabled) }
    public func runScheduledTaskNow(environmentID: String, taskID: String) async throws { try await forwardingTarget(operation: "running scheduled task").runScheduledTaskNow(environmentID: environmentID, taskID: taskID) }

    // MARK: - Scheduled Tasks CRUD
    public func readHostRoutineCrud(environmentID: String) async throws -> Bool? { try await forwardingTarget(operation: "reading host routine CRUD capability").readHostRoutineCrud(environmentID: environmentID) }
    public func createScheduledTask(environmentID: String, input: GoatScheduledTaskCreateInput) async throws -> GoatScheduledTask { try await forwardingTarget(operation: "creating scheduled task").createScheduledTask(environmentID: environmentID, input: input) }
    public func updateScheduledTask(environmentID: String, input: GoatScheduledTaskUpdateInput) async throws -> GoatScheduledTask { try await forwardingTarget(operation: "updating scheduled task").updateScheduledTask(environmentID: environmentID, input: input) }
    public func deleteScheduledTask(environmentID: String, taskID: String) async throws { try await forwardingTarget(operation: "deleting scheduled task").deleteScheduledTask(environmentID: environmentID, taskID: taskID) }
    public func rotateScheduledTaskWebhookSecret(environmentID: String, taskID: String) async throws -> GoatScheduledTaskWebhookRotationResult { try await forwardingTarget(operation: "rotating scheduled task webhook signing secret").rotateScheduledTaskWebhookSecret(environmentID: environmentID, taskID: taskID) }

    // MARK: - Host Notifications & Thread Settings
    public func loadHostNotificationSettings(environmentID: String) async throws -> HostNotificationSettingsSnapshot { try await forwardingTarget(operation: "loading notification settings").loadHostNotificationSettings(environmentID: environmentID) }
    public func updateHostNotificationSettings(environmentID: String, settings: HostNotificationSettings) async throws -> HostNotificationSettings { try await forwardingTarget(operation: "updating notification settings").updateHostNotificationSettings(environmentID: environmentID, settings: settings) }
    public func loadThreadServerSettings(environmentID: String) async throws -> SettingsThreadServerSettings { try await forwardingTarget(operation: "loading thread settings").loadThreadServerSettings(environmentID: environmentID) }
    public func updateThreadServerSettings(environmentID: String, patch: SettingsThreadServerSettingsPatch) async throws { try await forwardingTarget(operation: "updating thread settings").updateThreadServerSettings(environmentID: environmentID, patch: patch) }

    // MARK: - Memory & Legacy Memory
    public var canLoadMemory: Bool { readyForwardingTarget?.canLoadMemory ?? false }
    public func loadLegacyMemoryHubSettings(environmentID: String) async throws -> GoatCoreLegacyMemoryHubSettingsView { try await forwardingTarget(operation: "loading legacy Memory sharing").loadLegacyMemoryHubSettings(environmentID: environmentID) }
    public func updateLegacyMemoryHubSettings(environmentID: String, input: GoatCoreLegacyMemoryHubUpdateInput) async throws -> GoatCoreLegacyMemoryHubUpdateResult { try await forwardingTarget(operation: "updating legacy Memory sharing").updateLegacyMemoryHubSettings(environmentID: environmentID, input: input) }
    public func importLegacyMemory(environmentID: String, input: GoatCoreLegacyMemoryImportInput) async throws -> GoatCoreLegacyMemoryImportResult { try await forwardingTarget(operation: "importing legacy memory").importLegacyMemory(environmentID: environmentID, input: input) }
    public func listLegacyMemorySuggestions(environmentID: String, memorySpaceID: String) async throws -> [GoatCoreLegacyMemorySuggestion] { try await forwardingTarget(operation: "listing memory suggestions").listLegacyMemorySuggestions(environmentID: environmentID, memorySpaceID: memorySpaceID) }
    public func acceptLegacyMemorySuggestion(environmentID: String, memorySpaceID: String, suggestionID: String) async throws -> GoatCoreLegacyMemorySuggestionAcceptResult { try await forwardingTarget(operation: "accepting memory suggestion").acceptLegacyMemorySuggestion(environmentID: environmentID, memorySpaceID: memorySpaceID, suggestionID: suggestionID) }
    public func dismissLegacyMemorySuggestion(environmentID: String, memorySpaceID: String, suggestionID: String) async throws { try await forwardingTarget(operation: "dismissing memory suggestion").dismissLegacyMemorySuggestion(environmentID: environmentID, memorySpaceID: memorySpaceID, suggestionID: suggestionID) }
    public func subscribeLegacyMemoryConversationSettings(environmentID: String) async throws -> AsyncThrowingStream<GoatCoreLegacyMemoryConversationSettings, any Error> { try await forwardingTarget(operation: "subscribing to legacy conversation settings").subscribeLegacyMemoryConversationSettings(environmentID: environmentID) }
    public func updateLegacyMemoryConversationSettings(environmentID: String, patch: GoatCoreLegacyMemoryConversationPatch) async throws { try await forwardingTarget(operation: "updating legacy conversation settings").updateLegacyMemoryConversationSettings(environmentID: environmentID, patch: patch) }
    public func loadLegacyMemoryOwnerPolicy(environmentID: String) async throws -> GoatCoreLegacyMemoryOwnerPolicyView { try await forwardingTarget(operation: "loading memory owner policy").loadLegacyMemoryOwnerPolicy(environmentID: environmentID) }
    public func updateLegacyMemoryOwnerPolicy(environmentID: String, input: GoatCoreLegacyMemoryOwnerPolicyUpdateInput) async throws -> GoatCoreLegacyMemoryOwnerPolicyView { try await forwardingTarget(operation: "updating memory owner policy").updateLegacyMemoryOwnerPolicy(environmentID: environmentID, input: input) }
    public func revertLegacyMemoryResolution(environmentID: String, input: GoatCoreLegacyMemoryRevertInput) async throws -> GoatCoreLegacyMemoryRevertResult { try await forwardingTarget(operation: "reverting legacy memory resolution").revertLegacyMemoryResolution(environmentID: environmentID, input: input) }
    public func subscribeLegacyMemoryAccess(environmentID: String) async throws -> AsyncThrowingStream<GoatCoreLegacyMemoryAccessSnapshot, any Error> { try await forwardingTarget(operation: "subscribing to legacy memory access").subscribeLegacyMemoryAccess(environmentID: environmentID) }
    public func readLegacyMemorySource(environmentID: String, input: GoatCoreLegacyMemoryReadSourceInput) async throws -> GoatCoreLegacyMemorySourcePage { try await forwardingTarget(operation: "reading legacy memory source").readLegacyMemorySource(environmentID: environmentID, input: input) }
    public func loadLegacyMemoryHistory(environmentID: String, input: GoatCoreLegacyMemoryHistoryInput) async throws -> GoatCoreLegacyMemoryHistoryPage { try await forwardingTarget(operation: "loading legacy memory history").loadLegacyMemoryHistory(environmentID: environmentID, input: input) }
    public func loadLegacyMemorySyncStatus(environmentID: String, input: GoatCoreLegacyMemorySyncStatusInput) async throws -> GoatCoreLegacyMemorySyncStatus { try await forwardingTarget(operation: "loading legacy memory sync status").loadLegacyMemorySyncStatus(environmentID: environmentID, input: input) }
    public func subscribeLegacyMemoryChanges(environmentID: String, memorySpaceID: String) async throws -> AsyncThrowingStream<GoatCoreLegacyMemoryChangeSignal, any Error> { try await forwardingTarget(operation: "subscribing to legacy memory changes").subscribeLegacyMemoryChanges(environmentID: environmentID, memorySpaceID: memorySpaceID) }
    public func loadLegacyMemoryHubDiagnostics(environmentID: String) async throws -> GoatCoreLegacyMemoryHubDiagnostics { try await forwardingTarget(operation: "loading memory hub diagnostics").loadLegacyMemoryHubDiagnostics(environmentID: environmentID) }
    public func reconcileLegacyMemoryHub(environmentID: String, input: GoatCoreLegacyMemoryHubReconcileInput) async throws -> GoatCoreLegacyMemoryHubReconcileResult { try await forwardingTarget(operation: "reconciling memory hub").reconcileLegacyMemoryHub(environmentID: environmentID, input: input) }
    public func moveLegacyMemory(environmentID: String, request: GoatCoreLegacyMemoryMoveRequest) async throws -> GoatCoreLegacyMemoryMutationReceipt { try await forwardingTarget(operation: "moving legacy memory").moveLegacyMemory(environmentID: environmentID, request: request) }
    public func searchLegacyMemory(environmentID: String, input: GoatCoreLegacyMemorySearchInput) async throws -> GoatCoreLegacyMemoryPage { try await forwardingTarget(operation: "searching legacy memory").searchLegacyMemory(environmentID: environmentID, input: input) }
    public func listLegacyMemory(environmentID: String, input: GoatCoreLegacyMemoryListInput) async throws -> GoatCoreLegacyMemoryPage { try await forwardingTarget(operation: "listing legacy memory").listLegacyMemory(environmentID: environmentID, input: input) }
    public func readLegacyMemory(environmentID: String, input: GoatCoreLegacyMemoryReadInput) async throws -> GoatCoreLegacyMemoryItem { try await forwardingTarget(operation: "reading legacy memory").readLegacyMemory(environmentID: environmentID, input: input) }
    public func upsertLegacyMemory(environmentID: String, input: GoatCoreLegacyMemoryUpsertInput) async throws -> GoatCoreLegacyMemoryMutationReceipt { try await forwardingTarget(operation: "editing legacy memory").upsertLegacyMemory(environmentID: environmentID, input: input) }
    public func forgetLegacyMemory(environmentID: String, input: GoatCoreLegacyMemoryForgetInput) async throws -> GoatCoreLegacyMemoryMutationReceipt { try await forwardingTarget(operation: "forgetting legacy memory").forgetLegacyMemory(environmentID: environmentID, input: input) }
    public func loadLegacyMemoryProjectBinding(environmentID: String, input: GoatCoreLegacyMemoryProjectBindingGetInput) async throws -> GoatCoreLegacyMemoryProjectBinding { try await forwardingTarget(operation: "loading memory project binding").loadLegacyMemoryProjectBinding(environmentID: environmentID, input: input) }
    public func updateLegacyMemoryProjectBinding(environmentID: String, input: GoatCoreLegacyMemoryProjectBindingUpdateInput) async throws -> GoatCoreLegacyMemoryProjectBindingUpdateResult { try await forwardingTarget(operation: "updating memory project binding").updateLegacyMemoryProjectBinding(environmentID: environmentID, input: input) }
    public func resetLegacyMemoryReportAttempts(environmentID: String, input: GoatCoreLegacyMemoryReportResetInput) async throws -> GoatCoreLegacyMemoryReportResetResult { try await forwardingTarget(operation: "resetting memory report attempts").resetLegacyMemoryReportAttempts(environmentID: environmentID, input: input) }
    public func loadMemoryReachability() async throws -> [String: Bool] { try await forwardingTarget(operation: "loading memory reachability").loadMemoryReachability() }
    public func loadHostMemorySnapshot(environmentID: String) async throws -> GoatCoreMemorySnapshot { try await forwardingTarget(operation: "loading host memory").loadHostMemorySnapshot(environmentID: environmentID) }
    public func readHostMemoryFile(environmentID: String, path: String) async throws -> GoatCoreMemoryFileDocument { try await forwardingTarget(operation: "reading host memory").readHostMemoryFile(environmentID: environmentID, path: path) }
    public func subscribeMemorySettings(environmentID: String) async throws -> AsyncThrowingStream<GoatCoreMemorySettingsState, any Error> { try await forwardingTarget(operation: "subscribing to memory settings").subscribeMemorySettings(environmentID: environmentID) }
    public func updateMemorySettings(environmentID: String, patch: GoatCoreMemorySettingsPatch) async throws { try await forwardingTarget(operation: "updating memory settings").updateMemorySettings(environmentID: environmentID, patch: patch) }
    public func loadMemoryDreamProviders(environmentID: String) async throws -> [GoatCoreMemoryDreamProvider] { try await forwardingTarget(operation: "loading memory dream providers").loadMemoryDreamProviders(environmentID: environmentID) }
    public func readMemoryFile(environmentID: String, path: String, includeHistory: Bool) async throws -> GoatCoreMemoryFileDocument { try await forwardingTarget(operation: "reading memory file").readMemoryFile(environmentID: environmentID, path: path, includeHistory: includeHistory) }
    public func listMemoryHistoryRuns(environmentID: String, limit: Int) async throws -> [GoatCoreMemoryHistoryRun] { try await forwardingTarget(operation: "listing memory history").listMemoryHistoryRuns(environmentID: environmentID, limit: limit) }
    public func loadMemoryEffectivePrompt(environmentID: String) async throws -> GoatCoreMemoryEffectivePrompt { try await forwardingTarget(operation: "loading memory effective prompt").loadMemoryEffectivePrompt(environmentID: environmentID) }
    public func writeMemoryFile(environmentID: String, path: String, content: String, baseRevision: String) async throws -> GoatCoreMemoryEditResult { try await forwardingTarget(operation: "writing memory file").writeMemoryFile(environmentID: environmentID, path: path, content: content, baseRevision: baseRevision) }
    public func removeMemoryFile(environmentID: String, path: String, baseRevision: String) async throws -> GoatCoreMemoryRemoveResult { try await forwardingTarget(operation: "removing memory file").removeMemoryFile(environmentID: environmentID, path: path, baseRevision: baseRevision) }
    public func forgetMemoryFile(environmentID: String, path: String) async throws -> GoatCoreMemoryForgetResult { try await forwardingTarget(operation: "forgetting memory file").forgetMemoryFile(environmentID: environmentID, path: path) }
    public func subscribeMemoryStatus(environmentID: String) async throws -> AsyncThrowingStream<GoatCoreMemoryLiveStatus, any Error> { try await forwardingTarget(operation: "subscribing to memory status").subscribeMemoryStatus(environmentID: environmentID) }
    public func listMemoryFiles(environmentID: String, includeConflicts: Bool) async throws -> [GoatCoreMemoryFileEntry] { try await forwardingTarget(operation: "listing memory files").listMemoryFiles(environmentID: environmentID, includeConflicts: includeConflicts) }
    public func searchMemory(environmentID: String, query: String) async throws -> GoatCoreMemoryFullSearchResult { try await forwardingTarget(operation: "searching memory").searchMemory(environmentID: environmentID, query: query) }
    public func resetBotMemory(environmentID: String, botID: String) async throws -> GoatCoreMemoryBotResetResult { try await forwardingTarget(operation: "resetting bot memory").resetBotMemory(environmentID: environmentID, botID: botID) }
    public func loadMemoryExternalSources(environmentID: String) async throws -> GoatCoreMemoryExternalSources { try await forwardingTarget(operation: "loading external memory sources").loadMemoryExternalSources(environmentID: environmentID) }

    // MARK: - Project Overview
    public func loadProjectOverviewSnapshot() async throws -> SettingsProjectOverviewSnapshot { try await forwardingTarget(operation: "loading project overview").loadProjectOverviewSnapshot() }
    public func updateProjectOverviewMember(environmentID: String, projectID: String, update: SettingsProjectOverviewMemberUpdate) async throws { try await forwardingTarget(operation: "updating project").updateProjectOverviewMember(environmentID: environmentID, projectID: projectID, update: update) }
    public func deleteProjectOverviewMember(environmentID: String, projectID: String, force: Bool) async throws { try await forwardingTarget(operation: "removing project").deleteProjectOverviewMember(environmentID: environmentID, projectID: projectID, force: force) }
    public func loadProjectOverviewActionsFile(environmentID: String, workspaceRoot: String) async throws -> SettingsProjectFileResult { try await forwardingTarget(operation: "loading repository actions").loadProjectOverviewActionsFile(environmentID: environmentID, workspaceRoot: workspaceRoot) }
    public func updateProjectOverviewActions(environmentID: String, projectID: String, change: SettingsProjectOverviewActionChange) async throws { try await forwardingTarget(operation: "updating project actions").updateProjectOverviewActions(environmentID: environmentID, projectID: projectID, change: change) }
    public func clearProjectOverviewComposerDrafts(environmentID: String, projectID: String) async throws { try await forwardingTarget(operation: "clearing composer drafts").clearProjectOverviewComposerDrafts(environmentID: environmentID, projectID: projectID) }

    // MARK: - Provider Accounts
    public var canLoadProviderAccounts: Bool { readyForwardingTarget?.canLoadProviderAccounts ?? false }
    public func loadProviderAccounts(environmentID: String) async throws -> SettingsProviderEnvironment { try await forwardingTarget(operation: "loading provider accounts").loadProviderAccounts(environmentID: environmentID) }
    public func subscribeProviderAuth(environmentID: String, instanceID: String) async throws -> AsyncThrowingStream<SettingsProviderAuthState, any Error> { try await forwardingTarget(operation: "watching provider sign-in").subscribeProviderAuth(environmentID: environmentID, instanceID: instanceID) }
    public func startProviderAuth(environmentID: String, instanceID: String, methodID: String?) async throws -> SettingsProviderAuthState { try await forwardingTarget(operation: "starting provider sign-in").startProviderAuth(environmentID: environmentID, instanceID: instanceID, methodID: methodID) }
    public func respondProviderAuth(environmentID: String, instanceID: String, flowID: String, interactionID: String, response: SettingsProviderAuthResponse) async throws -> SettingsProviderAuthState { try await forwardingTarget(operation: "responding to provider sign-in").respondProviderAuth(environmentID: environmentID, instanceID: instanceID, flowID: flowID, interactionID: interactionID, response: response) }
    public func completeProviderAuth(environmentID: String, instanceID: String, flowID: String, callbackURL: String) async throws -> SettingsProviderAuthState { try await forwardingTarget(operation: "completing provider sign-in").completeProviderAuth(environmentID: environmentID, instanceID: instanceID, flowID: flowID, callbackURL: callbackURL) }
    public func cancelProviderAuth(environmentID: String, instanceID: String, flowID: String) async throws -> SettingsProviderAuthState { try await forwardingTarget(operation: "cancelling provider sign-in").cancelProviderAuth(environmentID: environmentID, instanceID: instanceID, flowID: flowID) }
    public func logoutProviderAuth(environmentID: String, instanceID: String) async throws -> SettingsProviderAuthState { try await forwardingTarget(operation: "signing out provider").logoutProviderAuth(environmentID: environmentID, instanceID: instanceID) }
    public func removeProviderAuthMethod(environmentID: String, instanceID: String, methodID: String) async throws -> SettingsProviderAuthState { try await forwardingTarget(operation: "removing provider sign-in").removeProviderAuthMethod(environmentID: environmentID, instanceID: instanceID, methodID: methodID) }
    public func mutateProviderInstance(environmentID: String, mutation: SettingsProviderInstanceMutation) async throws -> SettingsProviderEnvironment { try await forwardingTarget(operation: "updating provider account").mutateProviderInstance(environmentID: environmentID, mutation: mutation) }
    public func setProviderAccountAccent(environmentID: String, instanceID: String, accentColor: String?) async throws { try await forwardingTarget(operation: "changing account color").setProviderAccountAccent(environmentID: environmentID, instanceID: instanceID, accentColor: accentColor) }
    public func refreshProviderStatus(environmentID: String, instanceID: String, fresh: Bool, refreshModels: Bool) async throws -> SettingsProviderEnvironment { try await forwardingTarget(operation: "refreshing provider status").refreshProviderStatus(environmentID: environmentID, instanceID: instanceID, fresh: fresh, refreshModels: refreshModels) }
    public func subscribeProviderAccounts(environmentID: String) async throws -> AsyncThrowingStream<SettingsProviderEnvironment, any Error> { try await forwardingTarget(operation: "watching provider accounts").subscribeProviderAccounts(environmentID: environmentID) }

    // MARK: - New Task & Fleet
    public func loadNewTaskContext() async throws -> NewTaskContextSnapshot { try await forwardingTarget(operation: "loadNewTaskContext").loadNewTaskContext() }
    public func openScratchLocation(environmentId: String) async throws -> NewTaskStartLocation { try await forwardingTarget(operation: "openScratchLocation").openScratchLocation(environmentId: environmentId) }
    public func loadNewTaskBranches(environmentId: String, cwd: String, query: String, refKind: NewTaskRefKind, cursor: Int?, refresh: Bool) async throws -> NewTaskBranchPage { try await forwardingTarget(operation: "loadNewTaskBranches").loadNewTaskBranches(environmentId: environmentId, cwd: cwd, query: query, refKind: refKind, cursor: cursor, refresh: refresh) }
    public func switchNewTaskBranch(environmentId: String, cwd: String, refName: String) async throws -> String? { try await forwardingTarget(operation: "switchNewTaskBranch").switchNewTaskBranch(environmentId: environmentId, cwd: cwd, refName: refName) }
    public func enqueueNewThread(_ request: NewTaskEnqueueRequest) async throws -> GoatThreadRef { try await forwardingTarget(operation: "enqueueNewThread").enqueueNewThread(request) }
    public func newThreadEnqueueStatus(messageId: String) async throws -> GoatThreadRef? { try await forwardingTarget(operation: "newThreadEnqueueStatus").newThreadEnqueueStatus(messageId: messageId) }
    public func pendingNewThreadCreations() async throws -> [NewTaskPendingCreation] { try await forwardingTarget(operation: "pendingNewThreadCreations").pendingNewThreadCreations() }
    public var servesPendingNewThreadCreations: Bool { readyForwardingTarget?.servesPendingNewThreadCreations ?? false }
    public var canLoadProjectOverview: Bool { readyForwardingTarget?.canLoadProjectOverview ?? false }
    public var projectsManagerClient: (any ProjectsManagerClient)? { readyForwardingTarget?.projectsManagerClient }
    public func fleetTarget(environmentId: String) -> NewTaskFleetTarget? { (readyForwardingTarget as? any GoatCoreNewTaskFleetClient)?.fleetTarget(environmentId: environmentId) }
    public func uploadDraftAttachment(transportEnvironmentId: String, attachment: ComposerAttachmentItem, progress: @escaping @Sendable (Double) -> Void) async throws -> NewTaskUploadedAttachment { try await fleetClient("uploadDraftAttachment").uploadDraftAttachment(transportEnvironmentId: transportEnvironmentId, attachment: attachment, progress: progress) }
    public func startFleetThread(_ request: NewTaskFleetStartRequest) async throws -> GoatThreadRef { try await fleetClient("startFleetThread").startFleetThread(request) }
    public func openFleetMachine(environmentId: String) async throws -> [NewTaskProjectOption] { try await fleetClient("openFleetMachine").openFleetMachine(environmentId: environmentId) }

    // MARK: - Pull Requests V2 & Routing Verification
    public func loadPullRequestList(request: PullRequestListRequest) async throws -> PullRequestListPage { try await forwardingTarget(operation: "loading pull requests").loadPullRequestList(request: request) }
    public func loadPullRequestListStats(environmentID: String, refs: [PullRequestReference]) async throws -> [String: PullRequestDiffCounts] { try await forwardingTarget(operation: "loading pull request stats").loadPullRequestListStats(environmentID: environmentID, refs: refs) }
    public func invalidatePullRequests(environmentID: String, reference: PullRequestReference?) async throws { try await forwardingTarget(operation: "refreshing pull requests").invalidatePullRequests(environmentID: environmentID, reference: reference) }
    public func searchPullRequestFilterOptions(request: PullRequestFilterOptionsRequest) async throws -> PullRequestFilterOptionsResult { try await forwardingTarget(operation: "searching pull request filters").searchPullRequestFilterOptions(request: request) }
    public func loadPullRequestDetailV2(target: GoatPullRequestTarget) async throws -> PullRequestDetailRecord { try await forwardingTarget(operation: "loading pull request detail").loadPullRequestDetailV2(target: target) }
    public func loadPullRequestChecks(target: GoatPullRequestTarget) async throws -> [PrCheckRunItem] { try await forwardingTarget(operation: "loading pull request checks").loadPullRequestChecks(target: target) }
    public func loadPullRequestActivity(target: GoatPullRequestTarget) async throws -> PullRequestActivityRecord { try await forwardingTarget(operation: "loading pull request activity").loadPullRequestActivity(target: target) }
    public func loadPullRequestDiff(target: GoatPullRequestTarget, commit: String?, cursor: String?) async throws -> PullRequestDiffPage { try await forwardingTarget(operation: "loading pull request diff").loadPullRequestDiff(target: target, commit: commit, cursor: cursor) }
    public func loadPullRequestWithheldDiff(target: GoatPullRequestTarget, path: String, revision: String?) async throws -> DiffFileDetail { try await forwardingTarget(operation: "loading withheld file diff").loadPullRequestWithheldDiff(target: target, path: path, revision: revision) }
    public func loadPullRequestChangeBreakdown(target: GoatPullRequestTarget) async throws -> [PullRequestChangeBreakdownItem] { try await forwardingTarget(operation: "loading change breakdown").loadPullRequestChangeBreakdown(target: target) }
    public func loadPullRequestFilesViewed(target: GoatPullRequestTarget) async throws -> Set<String> { try await forwardingTarget(operation: "loading viewed files").loadPullRequestFilesViewed(target: target) }
    public func setPullRequestFilesViewed(target: GoatPullRequestTarget, updates: [String: Bool]) async throws -> Set<String> { try await forwardingTarget(operation: "updating viewed files").setPullRequestFilesViewed(target: target, updates: updates) }
    public func loadPullRequestStack(target: GoatPullRequestTarget) async throws -> PullRequestStackRecord? { try await forwardingTarget(operation: "loading pull request stack").loadPullRequestStack(target: target) }
    public func loadPullRequestLinkedThreads(target: GoatPullRequestTarget) async throws -> [PullRequestLinkedThread] { try await forwardingTarget(operation: "loading linked threads").loadPullRequestLinkedThreads(target: target) }
    public func loadPullRequestReviewGuide(target: GoatPullRequestTarget) async throws -> PullRequestReviewGuideEnvelope { try await forwardingTarget(operation: "loading review guide").loadPullRequestReviewGuide(target: target) }
    public func generatePullRequestReviewGuide(target: GoatPullRequestTarget) async throws -> PullRequestReviewGuideEnvelope { try await forwardingTarget(operation: "generating review guide").generatePullRequestReviewGuide(target: target) }
    public func runPullRequestAction(target: GoatPullRequestTarget, action: PullRequestMutationAction) async throws -> PullRequestDetailRecord { try await forwardingTarget(operation: "running pull request action").runPullRequestAction(target: target, action: action) }
    public func updatePullRequest(target: GoatPullRequestTarget, update: PullRequestFieldUpdate) async throws -> PullRequestDetailRecord { try await forwardingTarget(operation: "updating pull request").updatePullRequest(target: target, update: update) }
    public func submitPullRequestReview(target: GoatPullRequestTarget, submission: PRReviewSubmission) async throws { try await forwardingTarget(operation: "submitting pull request review").submitPullRequestReview(target: target, submission: submission) }
    public func postPullRequestComment(target: GoatPullRequestTarget, body: String) async throws { try await forwardingTarget(operation: "posting pull request comment").postPullRequestComment(target: target, body: body) }
    public func updatePullRequestComment(target: GoatPullRequestTarget, commentID: String, kind: PullRequestCommentKind, body: String) async throws { try await forwardingTarget(operation: "updating pull request comment").updatePullRequestComment(target: target, commentID: commentID, kind: kind, body: body) }
    public func replyToPullRequestThread(target: GoatPullRequestTarget, threadID: String, body: String) async throws -> ReviewThreadComment { try await forwardingTarget(operation: "replying to pull request discussion").replyToPullRequestThread(target: target, threadID: threadID, body: body) }
    public func setPullRequestThreadResolution(target: GoatPullRequestTarget, threadID: String, resolved: Bool) async throws -> ReviewThread { try await forwardingTarget(operation: "updating pull request discussion resolution").setPullRequestThreadResolution(target: target, threadID: threadID, resolved: resolved) }
    public func loadPullRequestThreadComments(target: GoatPullRequestTarget, threadID: String, cursor: String) async throws -> PullRequestThreadCommentsPage { try await forwardingTarget(operation: "loading discussion replies").loadPullRequestThreadComments(target: target, threadID: threadID, cursor: cursor) }
    public func setPullRequestReaction(target: GoatPullRequestTarget, subjectID: String?, content: PullRequestReactionKind, reacted: Bool) async throws { try await forwardingTarget(operation: "updating reaction").setPullRequestReaction(target: target, subjectID: subjectID, content: content, reacted: reacted) }
    public func loadPullRequestLabelCandidates(target: GoatPullRequestTarget) async throws -> PullRequestLabelCandidatesResult { try await forwardingTarget(operation: "loading label candidates").loadPullRequestLabelCandidates(target: target) }
    public func setPullRequestLabels(target: GoatPullRequestTarget, labels: [String], applied: Bool) async throws -> [PullRequestLabelItem] { try await forwardingTarget(operation: "updating pull request labels").setPullRequestLabels(target: target, labels: labels, applied: applied) }
    public func loadPullRequestReviewerCandidates(target: GoatPullRequestTarget, query: String?) async throws -> PullRequestReviewerCandidatesResult { try await forwardingTarget(operation: "loading reviewer candidates").loadPullRequestReviewerCandidates(target: target, query: query) }
    public func requestPullRequestReviewers(target: GoatPullRequestTarget, reviewers: [PullRequestReviewerInput], requested: Bool) async throws { try await forwardingTarget(operation: "requesting reviewers").requestPullRequestReviewers(target: target, reviewers: reviewers, requested: requested) }
    public func loadThreadLinkedPullRequests(thread: GoatThreadRef) async throws -> [ThreadLinkedPullRequestRecord] { try await forwardingTarget(operation: "loading thread pull requests").loadThreadLinkedPullRequests(thread: thread) }
    public func linkThreadPullRequest(thread: GoatThreadRef, input: String) async throws -> [ThreadLinkedPullRequestRecord] { try await forwardingTarget(operation: "linking pull request to thread").linkThreadPullRequest(thread: thread, input: input) }
    public func unlinkThreadPullRequest(thread: GoatThreadRef, pullRequestURL: String) async throws -> [ThreadLinkedPullRequestRecord] { try await forwardingTarget(operation: "unlinking pull request from thread").unlinkThreadPullRequest(thread: thread, pullRequestURL: pullRequestURL) }
    public func setThreadPullRequestWatch(thread: GoatThreadRef, pullRequestURL: String, watching: Bool) async throws -> [ThreadLinkedPullRequestRecord] { try await forwardingTarget(operation: "updating thread pull request watch").setThreadPullRequestWatch(thread: thread, pullRequestURL: pullRequestURL, watching: watching) }
    public var supportsPullRequestRoutingVerification: Bool { (readyForwardingTarget as? any PullRequestRoutingVerifying)?.supportsPullRequestRoutingVerification == true }
    public func loadPullRequestRoutingOrigin(target: GoatPullRequestTarget) async throws -> PullRequestRoutingOriginIdentity? { try await (try await forwardingTarget(operation: "verifying pull request routing origin") as? any PullRequestRoutingVerifying)?.loadPullRequestRoutingOrigin(target: target) }
    public func loadPullRequestRoutingIdentity(environmentID: String, host: String) async throws -> PullRequestRoutingAccountIdentity? { try await (try await forwardingTarget(operation: "verifying pull request routing identity") as? any PullRequestRoutingVerifying)?.loadPullRequestRoutingIdentity(environmentID: environmentID, host: host) }
    public func reportPullRequestRoutedState(target: GoatPullRequestTarget, state: PrState, isDraft: Bool) async { guard let verifier = (try? await forwardingTarget(operation: "reporting pull request state")) as? any PullRequestRoutingVerifying else { return }; await verifier.reportPullRequestRoutedState(target: target, state: state, isDraft: isDraft) }
}
