import Foundation

/// Lazy post-cutover client proxy owned by `GoatAppBootstrap`.
/// Defers opening `conversations.sqlite` / `shell-store.sqlite` until the first operation
/// runs AFTER `CutoverGatedGoatCoreClient` confirms Keychain cutover completed.
/// Holds a `weak` reference to `GoatAppBootstrap` (falling back honestly to `UnconfiguredGoatCoreClient`).
final class DeferredLiveGoatCoreClient: GoatCoreClientProtocol, LiveReconnectLifecycleClient, @unchecked Sendable {
    private weak var bootstrap: GoatAppBootstrap?

    init(bootstrap: GoatAppBootstrap) {
        self.bootstrap = bootstrap
    }

    func handleSceneDidBecomeActive() {
        (resolvedClientIfReady() as? any LiveReconnectLifecycleClient)?.handleSceneDidBecomeActive()
    }

    private func resolve() -> any GoatCoreClientProtocol {
        bootstrap?.resolveLiveClientPostCutover() ?? UnconfiguredGoatCoreClient()
    }

    func resolveForPenPairing() -> any GoatCoreClientProtocol {
        resolve()
    }

    func resolvedClientIfReady() -> (any GoatCoreClientProtocol)? {
        bootstrap?.resolvedLiveClientIfReady()
    }

    func loadWorkspaceSnapshot() async throws -> WorkspaceSnapshot {
        try await resolve().loadWorkspaceSnapshot()
    }

    func selectMachine(id: String) async throws -> WorkspaceSnapshot {
        try await resolve().selectMachine(id: id)
    }

    func reconnectMachine(id: String) async throws -> MachineSummary {
        try await resolve().reconnectMachine(id: id)
    }

    func removeMachine(id: String) async throws -> WorkspaceSnapshot {
        try await resolve().removeMachine(id: id)
    }

    func pairMachine(input: PairingMethodInput) async throws -> MachineSummary {
        try await resolve().pairMachine(input: input)
    }

    func launchBotPrompt(botID: String, prompt: String, modelID: String?) async throws -> ThreadSummary {
        try await resolve().launchBotPrompt(botID: botID, prompt: prompt, modelID: modelID)
    }

    func searchThreads(query: ThreadSearchQuery) async throws -> ThreadPageResult {
        try await resolve().searchThreads(query: query)
    }

    func setThreadPinned(threadID: String, isPinned: Bool) async throws -> ThreadSummary {
        try await resolve().setThreadPinned(threadID: threadID, isPinned: isPinned)
    }

    func setThreadArchived(threadID: String, isArchived: Bool) async throws -> ThreadSummary {
        try await resolve().setThreadArchived(threadID: threadID, isArchived: isArchived)
    }

    func resolveDecision(decisionID: String, action: InboxDecisionAction) async throws {
        try await resolve().resolveDecision(decisionID: decisionID, action: action)
    }

    func answerDecision(decisionID: String, answer: String) async throws {
        try await resolve().answerDecision(decisionID: decisionID, answer: answer)
    }

    func answerDecision(decisionID: String, answers: [String: ThreadUserInputAnswer]) async throws {
        try await resolve().answerDecision(decisionID: decisionID, answers: answers)
    }

    func dismissDecisionQuestion(decisionID: String) async throws {
        try await resolve().dismissDecisionQuestion(decisionID: decisionID)
    }

    func loadKeptItemOutput(threadID: String, itemID: String) async throws -> String {
        try await resolve().loadKeptItemOutput(threadID: threadID, itemID: itemID)
    }

    func loadWorkspaceMedia(threadID: String, path: String) async throws -> URL {
        try await resolve().loadWorkspaceMedia(threadID: threadID, path: path)
    }

    var canLoadWorkspaceMedia: Bool { resolvedClientIfReady()?.canLoadWorkspaceMedia ?? false }

    func loadThreadDetail(threadID: String, machineID: String?) async throws -> ThreadDetailSnapshot {
        try await resolve().loadThreadDetail(threadID: threadID, machineID: machineID)
    }

    func sendMessage(
        threadID: String,
        text: String,
        attachments: [ComposerAttachmentItem],
        configuration: ComposerConfiguration?
    ) async throws -> ThreadMessageItem {
        try await resolve().sendMessage(
            threadID: threadID,
            text: text,
            attachments: attachments,
            configuration: configuration
        )
    }

    func stopThreadRun(threadID: String) async throws -> ThreadDetailSnapshot {
        try await resolve().stopThreadRun(threadID: threadID)
    }

    func dispatchMessage(
        threadID: String,
        text: String,
        attachments: [ComposerAttachmentItem],
        configuration: ComposerConfiguration?,
        dispatchMode: ComposerDispatchMode
    ) async throws -> ComposerDispatchResult {
        try await resolve().dispatchMessage(
            threadID: threadID,
            text: text,
            attachments: attachments,
            configuration: configuration,
            dispatchMode: dispatchMode
        )
    }

    func resumeThread(threadID: String) async throws -> ThreadDetailSnapshot {
        try await resolve().resumeThread(threadID: threadID)
    }

    func updateComposerConfiguration(
        threadID: String,
        configuration: ComposerConfiguration
    ) async throws -> ComposerConfiguration {
        try await resolve().updateComposerConfiguration(threadID: threadID, configuration: configuration)
    }

    func queueOutboxMessage(
        threadID: String,
        text: String,
        attachments: [ComposerAttachmentItem]
    ) async throws -> OutboxMessageEntry {
        try await resolve().queueOutboxMessage(threadID: threadID, text: text, attachments: attachments)
    }

    func retryOutboxMessage(entryID: String) async throws -> ThreadMessageItem {
        try await resolve().retryOutboxMessage(entryID: entryID)
    }

    func cancelOutboxMessage(entryID: String) async throws {
        try await resolve().cancelOutboxMessage(entryID: entryID)
    }

    func loadLibrarySettings(identity: GoatAppIdentity) async throws -> LibrarySettingsSnapshot {
        try await resolve().loadLibrarySettings(identity: identity)
    }

    func updateNotificationPrivacy(_ mode: NotificationPrivacyMode) async throws -> NotificationPrivacyMode {
        try await resolve().updateNotificationPrivacy(mode)
    }

    func updateAppearancePreference(_ preference: AppearancePreference) async throws -> AppearancePreference {
        try await resolve().updateAppearancePreference(preference)
    }

    func clearVolatileCache() async throws -> StorageCacheBreakdown {
        try await resolve().clearVolatileCache()
    }

    func loadDiffSnapshot(threadID: String?, scope: DiffScope) async throws -> DiffSnapshot {
        try await resolve().loadDiffSnapshot(threadID: threadID, scope: scope)
    }

    func loadDiffFile(threadID: String?, scope: DiffScope, path: String) async throws -> DiffFileDetail {
        try await resolve().loadDiffFile(threadID: threadID, scope: scope, path: path)
    }

    func toggleDiffFileReviewed(threadID: String?, scope: DiffScope, path: String) async throws -> Bool {
        try await resolve().toggleDiffFileReviewed(threadID: threadID, scope: scope, path: path)
    }

    func loadDiffReviewComments(threadID: String?, path: String) async throws -> [PrReviewCommentItem] {
        try await resolve().loadDiffReviewComments(threadID: threadID, path: path)
    }

    func loadFilesSnapshot(threadID: String?, dirPath: String) async throws -> FilesSnapshot {
        try await resolve().loadFilesSnapshot(threadID: threadID, dirPath: dirPath)
    }

    func setDirectoryExpanded(threadID: String?, dirPath: String, expanded: Bool) async throws -> FilesSnapshot {
        try await resolve().setDirectoryExpanded(threadID: threadID, dirPath: dirPath, expanded: expanded)
    }

    func loadFilePreview(threadID: String?, path: String, startLine: Int, endLine: Int) async throws -> FilePreviewResult {
        try await resolve().loadFilePreview(threadID: threadID, path: path, startLine: startLine, endLine: endLine)
    }

    func searchFiles(threadID: String?, query: String, limit: Int) async throws -> [FileSearchMatchItem] {
        try await resolve().searchFiles(threadID: threadID, query: query, limit: limit)
    }

    func invalidateFilePath(threadID: String?, path: String) async throws -> FilesSnapshot {
        try await resolve().invalidateFilePath(threadID: threadID, path: path)
    }

    func loadTerminalSnapshot(threadID: String?) async throws -> TerminalSnapshot {
        try await resolve().loadTerminalSnapshot(threadID: threadID)
    }

    func selectTerminalSession(sessionID: String) async throws -> TerminalSnapshot {
        try await resolve().selectTerminalSession(sessionID: sessionID)
    }

    func createTerminalSession(threadID: String?, cwd: String?, title: String?) async throws -> TerminalSessionItem {
        try await resolve().createTerminalSession(threadID: threadID, cwd: cwd, title: title)
    }

    func sendTerminalInput(sessionID: String, input: String) async throws -> TerminalSessionItem {
        try await resolve().sendTerminalInput(sessionID: sessionID, input: input)
    }

    func clearTerminalScrollback(sessionID: String) async throws -> TerminalSessionItem {
        try await resolve().clearTerminalScrollback(sessionID: sessionID)
    }

    func reconnectTerminalSession(sessionID: String) async throws -> TerminalSessionItem {
        try await resolve().reconnectTerminalSession(sessionID: sessionID)
    }

    func closeTerminalSession(sessionID: String) async throws -> TerminalSnapshot {
        try await resolve().closeTerminalSession(sessionID: sessionID)
    }

    func loadPullRequests(filter: PrFilter) async throws -> PrSnapshot {
        try await resolve().loadPullRequests(filter: filter)
    }

    func loadPullRequestDetail(prID: String) async throws -> PrDetailItem {
        try await resolve().loadPullRequestDetail(prID: prID)
    }

    func setPullRequestWatched(prID: String, watched: Bool) async throws -> PrSummaryItem {
        try await resolve().setPullRequestWatched(prID: prID, watched: watched)
    }

    func performPullRequestAction(prID: String, action: PrActionKind) async throws -> PrDetailItem {
        try await resolve().performPullRequestAction(prID: prID, action: action)
    }

    func createDirectory(scope: FilesScope, path: String) async throws {
        try await resolve().createDirectory(scope: scope, path: path)
    }

    func loadFileContent(scope: FilesScope, path: String) async throws -> GoatFileContent {
        try await resolve().loadFileContent(scope: scope, path: path)
    }

    func fileAssetURL(scope: FilesScope, path: String) async throws -> URL {
        try await resolve().fileAssetURL(scope: scope, path: path)
    }

    func fileKind(scope: FilesScope, path: String) async throws -> FileEntryKind {
        try await resolve().fileKind(scope: scope, path: path)
    }

    func canWriteFiles(scope: FilesScope) async throws -> Bool {
        try await resolve().canWriteFiles(scope: scope)
    }

    func loadFilesSnapshot(scope: FilesScope, dirPath: String) async throws -> FilesSnapshot {
        try await resolve().loadFilesSnapshot(scope: scope, dirPath: dirPath)
    }

    func setDirectoryExpanded(scope: FilesScope, dirPath: String, expanded: Bool) async throws -> FilesSnapshot {
        try await resolve().setDirectoryExpanded(scope: scope, dirPath: dirPath, expanded: expanded)
    }

    func searchFiles(scope: FilesScope, query: String, limit: Int) async throws -> [FileSearchMatchItem] {
        try await resolve().searchFiles(scope: scope, query: query, limit: limit)
    }

    func invalidateFilePath(scope: FilesScope, path: String) async throws -> FilesSnapshot {
        try await resolve().invalidateFilePath(scope: scope, path: path)
    }

    func subscribeTerminalOutput(sessionID: String) async throws -> AsyncThrowingStream<Data, any Error> {
        try await resolve().subscribeTerminalOutput(sessionID: sessionID)
    }

    func terminalAccess(environmentID: String) async throws -> TerminalAccess {
        try await resolve().terminalAccess(environmentID: environmentID)
    }

    func openTerminal(threadID: String?, terminalID: String) async throws -> TerminalSnapshot {
        try await resolve().openTerminal(threadID: threadID, terminalID: terminalID)
    }

    func resizeTerminal(sessionID: String, cols: Int, rows: Int) async throws -> TerminalSessionItem {
        try await resolve().resizeTerminal(sessionID: sessionID, cols: cols, rows: rows)
    }

    func runTerminalProjectScript(threadID: String?, scriptID: String) async throws -> TerminalSnapshot {
        try await resolve().runTerminalProjectScript(threadID: threadID, scriptID: scriptID)
    }

    func loadThreadReview(thread: GoatThreadRef) async throws -> ThreadReviewSnapshot {
        try await resolve().loadThreadReview(thread: thread)
    }

    func appendReviewCommentDraft(thread: GoatThreadRef, formattedComment: String) async throws {
        try await resolve().appendReviewCommentDraft(thread: thread, formattedComment: formattedComment)
    }

    func loadThreadGitStatus(thread: GoatThreadRef) async throws -> ThreadGitStatusSnapshot {
        try await resolve().loadThreadGitStatus(thread: thread)
    }

    func loadThreadGitBranches(thread: GoatThreadRef, cursor: String?) async throws -> ThreadGitBranchPage {
        try await resolve().loadThreadGitBranches(thread: thread, cursor: cursor)
    }

    func runThreadGitAction(thread: GoatThreadRef, input: ThreadGitActionRequest) async throws -> ThreadGitActionOutcome {
        try await resolve().runThreadGitAction(thread: thread, input: input)
    }

    func pullThreadGitBranch(thread: GoatThreadRef) async throws -> ThreadGitActionOutcome {
        try await resolve().pullThreadGitBranch(thread: thread)
    }

    func createThreadGitBranch(thread: GoatThreadRef, branchName: String) async throws -> ThreadGitStatusSnapshot {
        try await resolve().createThreadGitBranch(thread: thread, branchName: branchName)
    }

    func checkoutThreadGitBranch(thread: GoatThreadRef, branchName: String) async throws -> ThreadGitStatusSnapshot {
        try await resolve().checkoutThreadGitBranch(thread: thread, branchName: branchName)
    }

    func createThreadGitWorktree(thread: GoatThreadRef, input: ThreadGitCreateWorktreeInput) async throws -> ThreadGitStatusSnapshot {
        try await resolve().createThreadGitWorktree(thread: thread, input: input)
    }

    func loadThreadChrome(threadID: String) async throws -> ThreadChromeSnapshot {
        try await resolve().loadThreadChrome(threadID: threadID)
    }

    func fetchMediaCapabilities(environmentId: String) async throws -> MediaCapabilitiesResponse {
        try await resolve().fetchMediaCapabilities(environmentId: environmentId)
    }

    func fetchMediaLibrary(environmentId: String, query: MediaLibraryQuery) async throws -> MediaLibraryPage {
        try await resolve().fetchMediaLibrary(environmentId: environmentId, query: query)
    }

    func updateMediaLibraryItem(environmentId: String, itemId: String, saved: Bool) async throws -> MediaLibraryItem {
        try await resolve().updateMediaLibraryItem(environmentId: environmentId, itemId: itemId, saved: saved)
    }

    func deleteMediaLibraryItem(environmentId: String, itemId: String) async throws {
        try await resolve().deleteMediaLibraryItem(environmentId: environmentId, itemId: itemId)
    }

    func generateMedia(environmentId: String, request: MediaGenerateRequest) async throws -> MediaGenerationResult {
        try await resolve().generateMedia(environmentId: environmentId, request: request)
    }

    func uploadMediaInput(environmentId: String, data: Data, mimeType: String) async throws -> MediaInputUploadResult {
        try await resolve().uploadMediaInput(environmentId: environmentId, data: data, mimeType: mimeType)
    }

    func setMediaProviderEnabled(environmentId: String, provider: String, enabled: Bool) async throws -> MediaCapabilitiesResponse {
        try await resolve().setMediaProviderEnabled(environmentId: environmentId, provider: provider, enabled: enabled)
    }

    func saveMediaProviderKey(environmentId: String, provider: String, apiKey: String) async throws -> MediaCapabilitiesResponse {
        try await resolve().saveMediaProviderKey(environmentId: environmentId, provider: provider, apiKey: apiKey)
    }

    func deleteMediaProviderKey(environmentId: String, provider: String) async throws -> MediaCapabilitiesResponse {
        try await resolve().deleteMediaProviderKey(environmentId: environmentId, provider: provider)
    }

    func resolveMediaFileURL(environmentId: String, path: String) async throws -> URL {
        try await resolve().resolveMediaFileURL(environmentId: environmentId, path: path)
    }

    func downloadMediaFile(
        environmentId: String,
        path: String,
        fileName: String?,
        mimeType: String?
    ) async throws -> MediaDownloadedFile {
        try await resolve().downloadMediaFile(
            environmentId: environmentId,
            path: path,
            fileName: fileName,
            mimeType: mimeType
        )
    }
}

extension DeferredLiveGoatCoreClient: SentAttachmentLoading {
    func loadSentAttachment(thread: GoatThreadRef, attachment: ThreadMessageAttachment) async throws -> Data {
        let resolved = resolve()
        guard let loader = SentAttachmentAccess.loader(resolved, for: thread) else {
            throw GoatCoreError.coreBindingNotAttached(operation: "loadSentAttachment")
        }
        return try await loader.loadSentAttachment(thread: thread, attachment: attachment)
    }
}

extension DeferredLiveGoatCoreClient: PullRequestRoutingVerifying {
    var supportsPullRequestRoutingVerification: Bool {
        (resolvedClientIfReady() as? any PullRequestRoutingVerifying)?.supportsPullRequestRoutingVerification == true
    }

    func loadPullRequestRoutingOrigin(target: GoatPullRequestTarget) async throws -> PullRequestRoutingOriginIdentity? {
        guard let verifier = resolve() as? any PullRequestRoutingVerifying else { return nil }
        return try await verifier.loadPullRequestRoutingOrigin(target: target)
    }

    func loadPullRequestRoutingIdentity(environmentID: String, host: String) async throws -> PullRequestRoutingAccountIdentity? {
        guard let verifier = resolve() as? any PullRequestRoutingVerifying else { return nil }
        return try await verifier.loadPullRequestRoutingIdentity(environmentID: environmentID, host: host)
    }

    func reportPullRequestRoutedState(target: GoatPullRequestTarget, state: PrState, isDraft: Bool) async {
        guard let verifier = resolvedClientIfReady() as? any PullRequestRoutingVerifying else { return }
        await verifier.reportPullRequestRoutedState(target: target, state: state, isDraft: isDraft)
    }
}

extension DeferredLiveGoatCoreClient: GoatArtifactsClientProtocol {
    func listArtifacts(machineID: String) async throws -> [ArtifactRecord] {
        try await GoatLibraryClientResolver.resolveArtifacts(resolve()).listArtifacts(machineID: machineID)
    }

    func getArtifact(machineID: String, artifactID: String) async throws -> ArtifactDetail {
        try await GoatLibraryClientResolver.resolveArtifacts(resolve()).getArtifact(
            machineID: machineID,
            artifactID: artifactID
        )
    }

    func readArtifactText(machineID: String, artifactID: String, version: Int) async throws -> ArtifactText {
        try await GoatLibraryClientResolver.resolveArtifacts(resolve()).readArtifactText(
            machineID: machineID,
            artifactID: artifactID,
            version: version
        )
    }

    func setArtifactPinned(
        machineID: String,
        artifactID: String,
        version: Int,
        pinned: Bool
    ) async throws -> ArtifactDetail {
        try await GoatLibraryClientResolver.resolveArtifacts(resolve()).setArtifactPinned(
            machineID: machineID,
            artifactID: artifactID,
            version: version,
            pinned: pinned
        )
    }

    func renameArtifact(machineID: String, artifactID: String, title: String) async throws -> ArtifactDetail {
        try await GoatLibraryClientResolver.resolveArtifacts(resolve()).renameArtifact(
            machineID: machineID,
            artifactID: artifactID,
            title: title
        )
    }

    func setArtifactStarred(machineID: String, artifactID: String, starred: Bool) async throws -> ArtifactDetail {
        try await GoatLibraryClientResolver.resolveArtifacts(resolve()).setArtifactStarred(
            machineID: machineID,
            artifactID: artifactID,
            starred: starred
        )
    }

    func deleteArtifact(machineID: String, artifactID: String, expectedVersion: Int) async throws {
        try await GoatLibraryClientResolver.resolveArtifacts(resolve()).deleteArtifact(
            machineID: machineID,
            artifactID: artifactID,
            expectedVersion: expectedVersion
        )
    }

    func restoreArtifact(
        machineID: String,
        artifactID: String,
        version: Int,
        expectedVersion: Int
    ) async throws -> ArtifactWrite {
        try await GoatLibraryClientResolver.resolveArtifacts(resolve()).restoreArtifact(
            machineID: machineID,
            artifactID: artifactID,
            version: version,
            expectedVersion: expectedVersion
        )
    }
}
