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
    /// Answers every question of a request at once, keyed by question id (RN `respondToThreadUserInput`:
    /// `runtime-request.respond` with `answers: Record<questionId, string | string[]>`,
    /// `packages/client-runtime/src/operations/commands.ts:210-214` and `:941-954`). An optional question left
    /// blank has no entry.
    func answerDecision(decisionID: String, answers: [String: ThreadUserInputAnswer]) async throws
    /// Closes a question without an answer (RN `dismissThreadUserInput`: `thread.user-input.dismiss`,
    /// `packages/client-runtime/src/operations/commands.ts:216-218` and `:956-965`).
    func dismissDecisionQuestion(decisionID: String) async throws
    func loadKeptItemOutput(threadID: String, itemID: String) async throws -> String
    /// A local file URL holding a workspace image or video the feed shows (RN `useMarkdownImageSource` and
    /// `resolveMarkdownMediaPreview`, `thread-feed/useThreadFeedMarkdown.tsx:196-206, 290-298`). `path` is the
    /// workspace-relative or absolute path the reply named.
    func loadWorkspaceMedia(threadID: String, path: String) async throws -> URL
    /// False while no binding can serve workspace media; the feed then draws the alt text without a tap.
    var canLoadWorkspaceMedia: Bool { get }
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

    // M4-A Developer Surfaces (Diff Viewer, Files Browser, Terminal, Pull Requests)
    func loadDiffSnapshot(threadID: String?, scope: DiffScope) async throws -> DiffSnapshot
    func loadDiffFile(threadID: String?, scope: DiffScope, path: String) async throws -> DiffFileDetail
    func toggleDiffFileReviewed(threadID: String?, scope: DiffScope, path: String) async throws -> Bool
    func loadDiffReviewComments(threadID: String?, path: String) async throws -> [PrReviewCommentItem]

    func loadFilesSnapshot(threadID: String?, dirPath: String) async throws -> FilesSnapshot
    func setDirectoryExpanded(threadID: String?, dirPath: String, expanded: Bool) async throws -> FilesSnapshot
    func loadFilePreview(threadID: String?, path: String, startLine: Int, endLine: Int) async throws -> FilePreviewResult
    func searchFiles(threadID: String?, query: String, limit: Int) async throws -> [FileSearchMatchItem]
    func invalidateFilePath(threadID: String?, path: String) async throws -> FilesSnapshot

    // MARK: Files host operations (s6b)
    /// RN `useWorkspaceNewFolder.tsx:23-25,62` creates a workspace directory.
    func createDirectory(scope: FilesScope, path: String) async throws
    /// RN `ThreadFilesRouteScreen.tsx:615,976-985` reads text and its truncation flag.
    func loadFileContent(scope: FilesScope, path: String) async throws -> GoatFileContent
    /// RN `ThreadFilesRouteScreen.tsx:636-649` resolves an image asset URL.
    func fileAssetURL(scope: FilesScope, path: String) async throws -> URL
    /// RN `ThreadFilesRouteScreen.tsx:557-562,619` distinguishes directories from files.
    func fileKind(scope: FilesScope, path: String) async throws -> FileEntryKind
    /// RN `useWorkspaceNewFolder.tsx:23-25` requires filesystem:write.
    func canWriteFiles(scope: FilesScope) async throws -> Bool
    /// RN `useFileTreeEntries.ts` / `FileTreeBrowser.tsx` read the tree of the screen's scope (project or thread folder).
    func loadFilesSnapshot(scope: FilesScope, dirPath: String) async throws -> FilesSnapshot
    func setDirectoryExpanded(scope: FilesScope, dirPath: String, expanded: Bool) async throws -> FilesSnapshot
    func searchFiles(scope: FilesScope, query: String, limit: Int) async throws -> [FileSearchMatchItem]
    func invalidateFilePath(scope: FilesScope, path: String) async throws -> FilesSnapshot

    func loadTerminalSnapshot(threadID: String?) async throws -> TerminalSnapshot
    func selectTerminalSession(sessionID: String) async throws -> TerminalSnapshot
    func createTerminalSession(threadID: String?, cwd: String?, title: String?) async throws -> TerminalSessionItem
    func sendTerminalInput(sessionID: String, input: String) async throws -> TerminalSessionItem
    func clearTerminalScrollback(sessionID: String) async throws -> TerminalSessionItem
    func reconnectTerminalSession(sessionID: String) async throws -> TerminalSessionItem
    func closeTerminalSession(sessionID: String) async throws -> TerminalSnapshot

    // MARK: Terminal host operations (s6b)
    /// RN ThreadTerminalRouteScreen.tsx streams PTY output to NativeTerminalSurface.
    func subscribeTerminalOutput(sessionID: String) async throws -> AsyncThrowingStream<Data, any Error>
    /// RN ThreadTerminalRouteScreen.tsx:117-129 checks read and operation access.
    func terminalAccess(environmentID: String) async throws -> TerminalAccess
    /// RN ThreadTerminalRouteScreen.tsx:123-140 opens the resolved terminal ID.
    func openTerminal(threadID: String?, terminalID: String) async throws -> TerminalSnapshot
    /// RN ThreadTerminalRouteScreen.tsx:203,600 resizes the shared PTY grid.
    func resizeTerminal(sessionID: String, cols: Int, rows: Int) async throws -> TerminalSessionItem
    /// RN ThreadRouteScreen.tsx:883-950 stages and launches the selected project script.
    func runTerminalProjectScript(threadID: String?, scriptID: String) async throws -> TerminalSnapshot

    func loadPullRequests(filter: PrFilter) async throws -> PrSnapshot
    func loadPullRequestDetail(prID: String) async throws -> PrDetailItem
    func setPullRequestWatched(prID: String, watched: Bool) async throws -> PrSummaryItem
    func performPullRequestAction(prID: String, action: PrActionKind) async throws -> PrDetailItem

    // Thread Review & Git (RN `ReviewSheet`, `ReviewCommentComposerSheet`, `GitOverviewSheet`, `GitCommitSheet`, `GitBranchesSheet`, `GitConfirmSheet`)
    func loadThreadReview(thread: GoatThreadRef) async throws -> ThreadReviewSnapshot
    func appendReviewCommentDraft(thread: GoatThreadRef, formattedComment: String) async throws
    func loadThreadGitStatus(thread: GoatThreadRef) async throws -> ThreadGitStatusSnapshot
    func loadThreadGitBranches(thread: GoatThreadRef, cursor: String?) async throws -> ThreadGitBranchPage
    func runThreadGitAction(thread: GoatThreadRef, input: ThreadGitActionRequest) async throws -> ThreadGitActionOutcome
    func pullThreadGitBranch(thread: GoatThreadRef) async throws -> ThreadGitActionOutcome
    func createThreadGitBranch(thread: GoatThreadRef, branchName: String) async throws -> ThreadGitStatusSnapshot
    func checkoutThreadGitBranch(thread: GoatThreadRef, branchName: String) async throws -> ThreadGitStatusSnapshot
    func createThreadGitWorktree(thread: GoatThreadRef, input: ThreadGitCreateWorktreeInput) async throws -> ThreadGitStatusSnapshot

    /// The thread screen's header data (git status, workspace, terminals, board, side chat).
    func loadThreadChrome(threadID: String) async throws -> ThreadChromeSnapshot

    // Media Studio (`apps/mobile/src/features/media-gen/api.ts`)
    func fetchMediaCapabilities(environmentId: String) async throws -> MediaCapabilitiesResponse
    func fetchMediaLibrary(environmentId: String, query: MediaLibraryQuery) async throws -> MediaLibraryPage
    func updateMediaLibraryItem(environmentId: String, itemId: String, saved: Bool) async throws -> MediaLibraryItem
    func deleteMediaLibraryItem(environmentId: String, itemId: String) async throws
    func generateMedia(environmentId: String, request: MediaGenerateRequest) async throws -> MediaGenerationResult
    func uploadMediaInput(environmentId: String, data: Data, mimeType: String) async throws -> MediaInputUploadResult
    func setMediaProviderEnabled(environmentId: String, provider: String, enabled: Bool) async throws -> MediaCapabilitiesResponse
    func saveMediaProviderKey(environmentId: String, provider: String, apiKey: String) async throws -> MediaCapabilitiesResponse
    func deleteMediaProviderKey(environmentId: String, provider: String) async throws -> MediaCapabilitiesResponse
    /// Resolves a host-relative `/api/media-gen/file/...` path via the paired host transport (`environmentMediaUri.ts`).
    func resolveMediaFileURL(environmentId: String, path: String) async throws -> URL
    /// Downloads a media item file through the paired host transport into a local file preserving filename/MIME (`mobileMediaShare.ts`).
    func downloadMediaFile(
        environmentId: String,
        path: String,
        fileName: String?,
        mimeType: String?
    ) async throws -> MediaDownloadedFile
}

public extension GoatCoreClientProtocol {
    /// Clients without a core binding have no header data: throw like every unbound operation.
    func loadThreadChrome(threadID: String) async throws -> ThreadChromeSnapshot {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadThreadChrome")
    }

    func subscribeTerminalOutput(sessionID: String) async throws -> AsyncThrowingStream<Data, any Error> {
        throw GoatCoreError.coreBindingNotAttached(operation: "subscribeTerminalOutput")
    }

    func createDirectory(scope: FilesScope, path: String) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "createDirectory")
    }

    func loadFileContent(scope: FilesScope, path: String) async throws -> GoatFileContent {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadFileContent")
    }

    func fileAssetURL(scope: FilesScope, path: String) async throws -> URL {
        throw GoatCoreError.coreBindingNotAttached(operation: "fileAssetURL")
    }

    func fileKind(scope: FilesScope, path: String) async throws -> FileEntryKind {
        throw GoatCoreError.coreBindingNotAttached(operation: "fileKind")
    }

    func canWriteFiles(scope: FilesScope) async throws -> Bool {
        throw GoatCoreError.coreBindingNotAttached(operation: "canWriteFiles")
    }

    /// A thread-only scope is what the thread-keyed calls serve; any other scope needs a bound client.
    func loadFilesSnapshot(scope: FilesScope, dirPath: String) async throws -> FilesSnapshot {
        guard scope.isThreadOnly else { throw GoatCoreError.coreBindingNotAttached(operation: "loadFilesSnapshot(scope:)") }
        return try await loadFilesSnapshot(threadID: scope.threadId, dirPath: dirPath)
    }

    func setDirectoryExpanded(scope: FilesScope, dirPath: String, expanded: Bool) async throws -> FilesSnapshot {
        guard scope.isThreadOnly else { throw GoatCoreError.coreBindingNotAttached(operation: "setDirectoryExpanded(scope:)") }
        return try await setDirectoryExpanded(threadID: scope.threadId, dirPath: dirPath, expanded: expanded)
    }

    func searchFiles(scope: FilesScope, query: String, limit: Int) async throws -> [FileSearchMatchItem] {
        guard scope.isThreadOnly else { throw GoatCoreError.coreBindingNotAttached(operation: "searchFiles(scope:)") }
        return try await searchFiles(threadID: scope.threadId, query: query, limit: limit)
    }

    func invalidateFilePath(scope: FilesScope, path: String) async throws -> FilesSnapshot {
        guard scope.isThreadOnly else { throw GoatCoreError.coreBindingNotAttached(operation: "invalidateFilePath(scope:)") }
        return try await invalidateFilePath(threadID: scope.threadId, path: path)
    }


    /// Convenience overload matching M2-B signature for plain-text sends.
    func sendMessage(threadID: String, text: String) async throws -> ThreadMessageItem {
        try await sendMessage(threadID: threadID, text: text, attachments: [], configuration: nil)
    }

    /// Convenience overload matching M2-B signature when machine scope is implicit.
    func loadThreadDetail(threadID: String) async throws -> ThreadDetailSnapshot {
        try await loadThreadDetail(threadID: threadID, machineID: nil)
    }

    // Default fail-closed implementations so existing conformers stay source-compatible until M3-INT attaches live RPCs.
    func loadThreadReview(thread: GoatThreadRef) async throws -> ThreadReviewSnapshot {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadThreadReview(\(thread.threadId))")
    }

    func appendReviewCommentDraft(thread: GoatThreadRef, formattedComment: String) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "appendReviewCommentDraft(\(thread.threadId))")
    }

    func loadThreadGitStatus(thread: GoatThreadRef) async throws -> ThreadGitStatusSnapshot {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadThreadGitStatus(\(thread.threadId))")
    }

    func loadThreadGitBranches(thread: GoatThreadRef, cursor: String?) async throws -> ThreadGitBranchPage {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadThreadGitBranches(\(thread.threadId))")
    }

    func runThreadGitAction(thread: GoatThreadRef, input: ThreadGitActionRequest) async throws -> ThreadGitActionOutcome {
        throw GoatCoreError.coreBindingNotAttached(operation: "runThreadGitAction(\(input.action.rawValue))")
    }

    func pullThreadGitBranch(thread: GoatThreadRef) async throws -> ThreadGitActionOutcome {
        throw GoatCoreError.coreBindingNotAttached(operation: "pullThreadGitBranch(\(thread.threadId))")
    }

    func createThreadGitBranch(thread: GoatThreadRef, branchName: String) async throws -> ThreadGitStatusSnapshot {
        throw GoatCoreError.coreBindingNotAttached(operation: "createThreadGitBranch(\(branchName))")
    }

    func checkoutThreadGitBranch(thread: GoatThreadRef, branchName: String) async throws -> ThreadGitStatusSnapshot {
        throw GoatCoreError.coreBindingNotAttached(operation: "checkoutThreadGitBranch(\(branchName))")
    }

    func createThreadGitWorktree(thread: GoatThreadRef, input: ThreadGitCreateWorktreeInput) async throws -> ThreadGitStatusSnapshot {
        throw GoatCoreError.coreBindingNotAttached(operation: "createThreadGitWorktree(\(input.newBranch))")
    }

    /// Default for clients that only bind the single-answer call. It forwards one typed answer or one single choice
    /// to `answerDecision(decisionID:answer:)`, the one shape that call can carry. Several answers, a multi-select or
    /// an empty set throw instead: joining them into one string would send the host an answer the user never gave.
    func answerDecision(decisionID: String, answers: [String: ThreadUserInputAnswer]) async throws {
        guard answers.count == 1, case .text(let answer)? = answers.values.first else {
            throw GoatCoreError.coreBindingNotAttached(operation: "answerDecision(\(decisionID), \(answers.count) answers)")
        }
        try await answerDecision(decisionID: decisionID, answer: answer)
    }

    func dismissDecisionQuestion(decisionID: String) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "dismissDecisionQuestion(\(decisionID))")
    }
    func terminalAccess(environmentID: String) async throws -> TerminalAccess {
        throw GoatCoreError.coreBindingNotAttached(operation: "terminalAccess")
    }
    func openTerminal(threadID: String?, terminalID: String) async throws -> TerminalSnapshot {
        throw GoatCoreError.coreBindingNotAttached(operation: "openTerminal")
    }
    func resizeTerminal(sessionID: String, cols: Int, rows: Int) async throws -> TerminalSessionItem {
        throw GoatCoreError.coreBindingNotAttached(operation: "resizeTerminal")
    }
    func runTerminalProjectScript(threadID: String?, scriptID: String) async throws -> TerminalSnapshot {
        throw GoatCoreError.coreBindingNotAttached(operation: "runTerminalProjectScript")
    }

    func loadKeptItemOutput(threadID: String, itemID: String) async throws -> String {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadKeptItemOutput")
    }

    func loadWorkspaceMedia(threadID: String, path: String) async throws -> URL {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadWorkspaceMedia")
    }

    var canLoadWorkspaceMedia: Bool { false }

    // Default fail-closed Media Studio implementations until M3-INT attaches live host endpoints.
    func fetchMediaCapabilities(environmentId: String) async throws -> MediaCapabilitiesResponse {
        throw GoatCoreError.coreBindingNotAttached(operation: "fetchMediaCapabilities(\(environmentId))")
    }

    func fetchMediaLibrary(environmentId: String, query: MediaLibraryQuery) async throws -> MediaLibraryPage {
        throw GoatCoreError.coreBindingNotAttached(operation: "fetchMediaLibrary(\(environmentId))")
    }

    func updateMediaLibraryItem(environmentId: String, itemId: String, saved: Bool) async throws -> MediaLibraryItem {
        throw GoatCoreError.coreBindingNotAttached(operation: "updateMediaLibraryItem(\(itemId))")
    }

    func deleteMediaLibraryItem(environmentId: String, itemId: String) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "deleteMediaLibraryItem(\(itemId))")
    }

    func generateMedia(environmentId: String, request: MediaGenerateRequest) async throws -> MediaGenerationResult {
        throw GoatCoreError.coreBindingNotAttached(operation: "generateMedia(\(request.operation.rawValue))")
    }

    func uploadMediaInput(environmentId: String, data: Data, mimeType: String) async throws -> MediaInputUploadResult {
        throw GoatCoreError.coreBindingNotAttached(operation: "uploadMediaInput(\(mimeType))")
    }

    func setMediaProviderEnabled(environmentId: String, provider: String, enabled: Bool) async throws -> MediaCapabilitiesResponse {
        throw GoatCoreError.coreBindingNotAttached(operation: "setMediaProviderEnabled(\(provider))")
    }

    func saveMediaProviderKey(environmentId: String, provider: String, apiKey: String) async throws -> MediaCapabilitiesResponse {
        throw GoatCoreError.coreBindingNotAttached(operation: "saveMediaProviderKey(\(provider))")
    }

    func deleteMediaProviderKey(environmentId: String, provider: String) async throws -> MediaCapabilitiesResponse {
        throw GoatCoreError.coreBindingNotAttached(operation: "deleteMediaProviderKey(\(provider))")
    }

    func resolveMediaFileURL(environmentId: String, path: String) async throws -> URL {
        throw GoatCoreError.coreBindingNotAttached(operation: "resolveMediaFileURL(\(path))")
    }

    func downloadMediaFile(
        environmentId: String,
        path: String,
        fileName: String?,
        mimeType: String?
    ) async throws -> MediaDownloadedFile {
        throw GoatCoreError.coreBindingNotAttached(operation: "downloadMediaFile(\(path))")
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

    public func loadDiffSnapshot(threadID: String?, scope: DiffScope) async throws -> DiffSnapshot {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadDiffSnapshot(\(scope.rawValue))")
    }

    public func loadDiffFile(threadID: String?, scope: DiffScope, path: String) async throws -> DiffFileDetail {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadDiffFile(\(path))")
    }

    public func toggleDiffFileReviewed(threadID: String?, scope: DiffScope, path: String) async throws -> Bool {
        throw GoatCoreError.coreBindingNotAttached(operation: "toggleDiffFileReviewed(\(path))")
    }

    public func loadDiffReviewComments(threadID: String?, path: String) async throws -> [PrReviewCommentItem] {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadDiffReviewComments(\(path))")
    }

    public func loadFilesSnapshot(threadID: String?, dirPath: String) async throws -> FilesSnapshot {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadFilesSnapshot(\(dirPath))")
    }

    public func setDirectoryExpanded(threadID: String?, dirPath: String, expanded: Bool) async throws -> FilesSnapshot {
        throw GoatCoreError.coreBindingNotAttached(operation: "setDirectoryExpanded(\(dirPath))")
    }

    public func loadFilePreview(
        threadID: String?,
        path: String,
        startLine: Int,
        endLine: Int
    ) async throws -> FilePreviewResult {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadFilePreview(\(path))")
    }

    public func searchFiles(threadID: String?, query: String, limit: Int) async throws -> [FileSearchMatchItem] {
        throw GoatCoreError.coreBindingNotAttached(operation: "searchFiles(\(query))")
    }

    public func invalidateFilePath(threadID: String?, path: String) async throws -> FilesSnapshot {
        throw GoatCoreError.coreBindingNotAttached(operation: "invalidateFilePath(\(path))")
    }

    public func loadTerminalSnapshot(threadID: String?) async throws -> TerminalSnapshot {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadTerminalSnapshot")
    }

    public func selectTerminalSession(sessionID: String) async throws -> TerminalSnapshot {
        throw GoatCoreError.coreBindingNotAttached(operation: "selectTerminalSession(\(sessionID))")
    }

    public func createTerminalSession(
        threadID: String?,
        cwd: String?,
        title: String?
    ) async throws -> TerminalSessionItem {
        throw GoatCoreError.coreBindingNotAttached(operation: "createTerminalSession")
    }

    public func sendTerminalInput(sessionID: String, input: String) async throws -> TerminalSessionItem {
        throw GoatCoreError.coreBindingNotAttached(operation: "sendTerminalInput(\(sessionID))")
    }

    public func clearTerminalScrollback(sessionID: String) async throws -> TerminalSessionItem {
        throw GoatCoreError.coreBindingNotAttached(operation: "clearTerminalScrollback(\(sessionID))")
    }

    public func reconnectTerminalSession(sessionID: String) async throws -> TerminalSessionItem {
        throw GoatCoreError.coreBindingNotAttached(operation: "reconnectTerminalSession(\(sessionID))")
    }

    public func closeTerminalSession(sessionID: String) async throws -> TerminalSnapshot {
        throw GoatCoreError.coreBindingNotAttached(operation: "closeTerminalSession(\(sessionID))")
    }

    public func loadPullRequests(filter: PrFilter) async throws -> PrSnapshot {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadPullRequests")
    }

    public func loadPullRequestDetail(prID: String) async throws -> PrDetailItem {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadPullRequestDetail(\(prID))")
    }

    public func setPullRequestWatched(prID: String, watched: Bool) async throws -> PrSummaryItem {
        throw GoatCoreError.coreBindingNotAttached(operation: "setPullRequestWatched(\(prID))")
    }

    public func performPullRequestAction(prID: String, action: PrActionKind) async throws -> PrDetailItem {
        throw GoatCoreError.coreBindingNotAttached(operation: "performPullRequestAction(\(prID))")
    }
}
