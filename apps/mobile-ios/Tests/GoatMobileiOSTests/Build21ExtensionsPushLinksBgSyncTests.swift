import Foundation
import XCTest
@testable import GoatMobileiOSCore

// MARK: - Behavioral Test Double

private final class Build21MockCoreClient: GoatCoreClientProtocol, @unchecked Sendable {
    private let lock = NSLock()
    var resolvedDecisions: [(id: String, action: InboxDecisionAction)] = []
    var answeredDecisions: [(id: String, answer: String)] = []
    var sentMessages: [(threadID: String, text: String)] = []
    var queuedOutboxMessages: [(threadID: String, text: String)] = []
    var retriedOutboxEntryIDs: [String] = []
    var loadWorkspaceCount = 0

    var sendMessageError: (any Error)?
    var resolveDecisionError: (any Error)?
    var hangResolveDecisionUntilCancelled = false
    var hangLoadWorkspaceUntilCancelled = false
    var callOrder: [String] = []
    var retryErrorByEntryID: [String: any Error] = [:]
    var retryLocalTimeByEntryID: [String: ThreadMessageLocalTime] = [:]
    var pendingCreationsFixture: [NewTaskPendingCreation] = []
    var workspaceSnapshotFixture: WorkspaceSnapshot = {
        let machine = MachineSummary(
            id: "env-1",
            name: "Mac Studio",
            transportLabel: "LAN",
            status: .online,
            activeThreadCount: 1,
            hostAddress: "studio.local"
        )
        return WorkspaceSnapshot(
            accountInitials: "G",
            activeMachine: machine,
            machines: [machine],
            bots: [],
            threads: [],
            inboxItems: [
                InboxDecisionItem(
                    id: "dec-1",
                    threadID: "env-1::thr-1",
                    kind: .approval,
                    title: "Approve tool call",
                    summary: "Run tests?",
                    requiresBiometricApproval: false,
                    machineID: "env-1",
                    createdAt: Date()
                ),
            ],
            librarySections: []
        )
    }()

    private func unimplemented(_ name: String) throws -> Never {
        throw GoatCoreError.coreBindingNotAttached(operation: name)
    }

    private static func waitUntilCancelled() async throws {
        let state = LockedContinuationBox()
        try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                state.store(continuation)
            }
        } onCancel: {
            state.cancel()
        }
    }

    func loadWorkspaceSnapshot() async throws -> WorkspaceSnapshot {
        let shouldHang = lock.withLock { () -> Bool in
            loadWorkspaceCount += 1
            callOrder.append("loadWorkspaceSnapshot")
            return hangLoadWorkspaceUntilCancelled
        }
        if shouldHang {
            try await Self.waitUntilCancelled()
        }
        return lock.withLock { workspaceSnapshotFixture }
    }

    func selectMachine(id: String) async throws -> WorkspaceSnapshot { try unimplemented("selectMachine") }
    func reconnectMachine(id: String) async throws -> MachineSummary { try unimplemented("reconnectMachine") }
    func removeMachine(id: String) async throws -> WorkspaceSnapshot { try unimplemented("removeMachine") }
    func pairMachine(input: PairingMethodInput) async throws -> MachineSummary { try unimplemented("pairMachine") }
    func launchBotPrompt(botID: String, prompt: String, modelID: String?) async throws -> ThreadSummary { try unimplemented("launchBotPrompt") }
    func searchThreads(query: ThreadSearchQuery) async throws -> ThreadPageResult { try unimplemented("searchThreads") }
    func setThreadPinned(threadID: String, isPinned: Bool) async throws -> ThreadSummary { try unimplemented("setThreadPinned") }
    func setThreadArchived(threadID: String, isArchived: Bool) async throws -> ThreadSummary { try unimplemented("setThreadArchived") }

    func resolveDecision(decisionID: String, action: InboxDecisionAction) async throws {
        if let err = lock.withLock({ resolveDecisionError }) {
            throw err
        }
        let shouldHang = lock.withLock { hangResolveDecisionUntilCancelled }
        if shouldHang {
            try await Self.waitUntilCancelled()
        }
        lock.withLock { resolvedDecisions.append((decisionID, action)) }
    }

    func answerDecision(decisionID: String, answer: String) async throws {
        lock.withLock { answeredDecisions.append((decisionID, answer)) }
    }

    func loadThreadDetail(threadID: String, machineID: String?) async throws -> ThreadDetailSnapshot { try unimplemented("loadThreadDetail") }

    func sendMessage(
        threadID: String,
        text: String,
        attachments: [ComposerAttachmentItem],
        configuration: ComposerConfiguration?
    ) async throws -> ThreadMessageItem {
        if let err = lock.withLock({ sendMessageError }) {
            throw err
        }
        lock.withLock { sentMessages.append((threadID, text)) }
        return ThreadMessageItem(id: "msg-1", role: .user, authorLabel: "You", body: text, timestampLabel: "", isStreaming: false)
    }

    func stopThreadRun(threadID: String) async throws -> ThreadDetailSnapshot { try unimplemented("stopThreadRun") }
    func updateComposerConfiguration(threadID: String, configuration: ComposerConfiguration) async throws -> ComposerConfiguration { try unimplemented("updateComposerConfiguration") }

    func queueOutboxMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem]) async throws -> OutboxMessageEntry {
        lock.withLock { queuedOutboxMessages.append((threadID, text)) }
        return OutboxMessageEntry(id: "outbox-1", threadID: threadID, text: text, attachments: attachments, createdAt: Date(), status: .queued)
    }

    func retryOutboxMessage(entryID: String) async throws -> ThreadMessageItem {
        let (err, localTime) = lock.withLock { () -> ((any Error)?, ThreadMessageLocalTime) in
            retriedOutboxEntryIDs.append(entryID)
            callOrder.append("retryOutboxMessage:\(entryID)")
            return (retryErrorByEntryID[entryID], retryLocalTimeByEntryID[entryID] ?? .now)
        }
        if let err { throw err }
        return ThreadMessageItem(id: entryID, role: .user, authorLabel: "You", body: "retried", timestampLabel: "", isStreaming: false, localTime: localTime)
    }

    func cancelOutboxMessage(entryID: String) async throws {}
    func pendingNewThreadCreations() async throws -> [NewTaskPendingCreation] { lock.withLock { pendingCreationsFixture } }

    func loadLibrarySettings(identity: GoatAppIdentity) async throws -> LibrarySettingsSnapshot { try unimplemented("loadLibrarySettings") }
    func updateNotificationPrivacy(_ mode: NotificationPrivacyMode) async throws -> NotificationPrivacyMode { mode }
    func updateAppearancePreference(_ preference: AppearancePreference) async throws -> AppearancePreference { preference }
    func clearVolatileCache() async throws -> StorageCacheBreakdown { try unimplemented("clearVolatileCache") }
    func loadDiffSnapshot(threadID: String?, scope: DiffScope) async throws -> DiffSnapshot { try unimplemented("loadDiffSnapshot") }
    func loadDiffFile(threadID: String?, scope: DiffScope, path: String) async throws -> DiffFileDetail { try unimplemented("loadDiffFile") }
    func toggleDiffFileReviewed(threadID: String?, scope: DiffScope, path: String) async throws -> Bool { false }
    func loadDiffReviewComments(threadID: String?, path: String) async throws -> [PrReviewCommentItem] { [] }
    func loadFilesSnapshot(threadID: String?, dirPath: String) async throws -> FilesSnapshot { try unimplemented("loadFilesSnapshot") }
    func setDirectoryExpanded(threadID: String?, dirPath: String, expanded: Bool) async throws -> FilesSnapshot { try unimplemented("setDirectoryExpanded") }
    func loadFilePreview(threadID: String?, path: String, startLine: Int, endLine: Int) async throws -> FilePreviewResult { try unimplemented("loadFilePreview") }
    func searchFiles(threadID: String?, query: String, limit: Int) async throws -> [FileSearchMatchItem] { [] }
    func invalidateFilePath(threadID: String?, path: String) async throws -> FilesSnapshot { try unimplemented("invalidateFilePath") }
    func loadTerminalSnapshot(threadID: String?) async throws -> TerminalSnapshot { try unimplemented("loadTerminalSnapshot") }
    func selectTerminalSession(sessionID: String) async throws -> TerminalSnapshot { try unimplemented("selectTerminalSession") }
    func createTerminalSession(threadID: String?, cwd: String?, title: String?) async throws -> TerminalSessionItem { try unimplemented("createTerminalSession") }
    func sendTerminalInput(sessionID: String, input: String) async throws -> TerminalSessionItem { try unimplemented("sendTerminalInput") }
    func clearTerminalScrollback(sessionID: String) async throws -> TerminalSessionItem { try unimplemented("clearTerminalScrollback") }
    func reconnectTerminalSession(sessionID: String) async throws -> TerminalSessionItem { try unimplemented("reconnectTerminalSession") }
    func closeTerminalSession(sessionID: String) async throws -> TerminalSnapshot { try unimplemented("closeTerminalSession") }
    func loadPullRequests(filter: PrFilter) async throws -> PrSnapshot { try unimplemented("loadPullRequests") }
    func loadPullRequestDetail(prID: String) async throws -> PrDetailItem { try unimplemented("loadPullRequestDetail") }
    func setPullRequestWatched(prID: String, watched: Bool) async throws -> PrSummaryItem { try unimplemented("setPullRequestWatched") }
    func performPullRequestAction(prID: String, action: PrActionKind) async throws -> PrDetailItem { try unimplemented("performPullRequestAction") }
    func loadHostMemorySnapshot(environmentID: String) async throws -> GoatCoreMemorySnapshot { try unimplemented("loadHostMemorySnapshot") }
    func loadMemoryReachability() async throws -> [String: Bool] { [:] }
    func readHostMemoryFile(environmentID: String, path: String) async throws -> GoatCoreMemoryFileDocument { try unimplemented("readHostMemoryFile") }
    func subscribeMemorySettings(environmentID: String) async throws -> AsyncThrowingStream<GoatCoreMemorySettingsState, any Error> { try unimplemented("subscribeMemorySettings") }
    func updateMemorySettings(environmentID: String, patch: GoatCoreMemorySettingsPatch) async throws {}
    func loadMemoryDreamProviders(environmentID: String) async throws -> [GoatCoreMemoryDreamProvider] { [] }
    func readMemoryFile(environmentID: String, path: String, includeHistory: Bool) async throws -> GoatCoreMemoryFileDocument { try unimplemented("readMemoryFile") }
    func listMemoryHistoryRuns(environmentID: String, limit: Int) async throws -> [GoatCoreMemoryHistoryRun] { [] }
    func loadMemoryEffectivePrompt(environmentID: String) async throws -> GoatCoreMemoryEffectivePrompt { try unimplemented("loadMemoryEffectivePrompt") }
    func writeMemoryFile(environmentID: String, path: String, content: String, baseRevision: String) async throws -> GoatCoreMemoryEditResult { try unimplemented("writeMemoryFile") }
    func removeMemoryFile(environmentID: String, path: String, baseRevision: String) async throws -> GoatCoreMemoryRemoveResult { try unimplemented("removeMemoryFile") }
    func forgetMemoryFile(environmentID: String, path: String) async throws -> GoatCoreMemoryForgetResult { try unimplemented("forgetMemoryFile") }
    func subscribeMemoryStatus(environmentID: String) async throws -> AsyncThrowingStream<GoatCoreMemoryLiveStatus, any Error> { try unimplemented("subscribeMemoryStatus") }
    func listMemoryFiles(environmentID: String, includeConflicts: Bool) async throws -> [GoatCoreMemoryFileEntry] { [] }
    func searchMemory(environmentID: String, query: String) async throws -> GoatCoreMemoryFullSearchResult { try unimplemented("searchMemory") }
    func resetBotMemory(environmentID: String, botID: String) async throws -> GoatCoreMemoryBotResetResult { try unimplemented("resetBotMemory") }
    func loadMemoryExternalSources(environmentID: String) async throws -> GoatCoreMemoryExternalSources { try unimplemented("loadMemoryExternalSources") }
    func resetLegacyMemoryReportAttempts(environmentID: String, input: GoatCoreLegacyMemoryReportResetInput) async throws -> GoatCoreLegacyMemoryReportResetResult { try unimplemented("resetLegacyMemoryReportAttempts") }
    func loadLegacyMemoryProjectBinding(environmentID: String, input: GoatCoreLegacyMemoryProjectBindingGetInput) async throws -> GoatCoreLegacyMemoryProjectBinding { try unimplemented("loadLegacyMemoryProjectBinding") }
    func updateLegacyMemoryProjectBinding(environmentID: String, input: GoatCoreLegacyMemoryProjectBindingUpdateInput) async throws -> GoatCoreLegacyMemoryProjectBindingUpdateResult { try unimplemented("updateLegacyMemoryProjectBinding") }
    func forgetLegacyMemory(environmentID: String, input: GoatCoreLegacyMemoryForgetInput) async throws -> GoatCoreLegacyMemoryMutationReceipt { try unimplemented("forgetLegacyMemory") }
    func upsertLegacyMemory(environmentID: String, input: GoatCoreLegacyMemoryUpsertInput) async throws -> GoatCoreLegacyMemoryMutationReceipt { try unimplemented("upsertLegacyMemory") }
    func readLegacyMemory(environmentID: String, input: GoatCoreLegacyMemoryReadInput) async throws -> GoatCoreLegacyMemoryItem { try unimplemented("readLegacyMemory") }
    func listLegacyMemory(environmentID: String, input: GoatCoreLegacyMemoryListInput) async throws -> GoatCoreLegacyMemoryPage { try unimplemented("listLegacyMemory") }
    func searchLegacyMemory(environmentID: String, input: GoatCoreLegacyMemorySearchInput) async throws -> GoatCoreLegacyMemoryPage { try unimplemented("searchLegacyMemory") }
    func moveLegacyMemory(environmentID: String, request: GoatCoreLegacyMemoryMoveRequest) async throws -> GoatCoreLegacyMemoryMutationReceipt { try unimplemented("moveLegacyMemory") }
    func subscribeLegacyMemoryChanges(environmentID: String, memorySpaceID: String) async throws -> AsyncThrowingStream<GoatCoreLegacyMemoryChangeSignal, any Error> { try unimplemented("subscribeLegacyMemoryChanges") }
    func loadLegacyMemoryHubDiagnostics(environmentID: String) async throws -> GoatCoreLegacyMemoryHubDiagnostics { try unimplemented("loadLegacyMemoryHubDiagnostics") }
    func reconcileLegacyMemoryHub(environmentID: String, input: GoatCoreLegacyMemoryHubReconcileInput) async throws -> GoatCoreLegacyMemoryHubReconcileResult { try unimplemented("reconcileLegacyMemoryHub") }
    func loadLegacyMemoryHistory(environmentID: String, input: GoatCoreLegacyMemoryHistoryInput) async throws -> GoatCoreLegacyMemoryHistoryPage { try unimplemented("loadLegacyMemoryHistory") }
    func loadLegacyMemorySyncStatus(environmentID: String, input: GoatCoreLegacyMemorySyncStatusInput) async throws -> GoatCoreLegacyMemorySyncStatus { try unimplemented("loadLegacyMemorySyncStatus") }
    func readLegacyMemorySource(environmentID: String, input: GoatCoreLegacyMemoryReadSourceInput) async throws -> GoatCoreLegacyMemorySourcePage { try unimplemented("readLegacyMemorySource") }
    func subscribeLegacyMemoryAccess(environmentID: String) async throws -> AsyncThrowingStream<GoatCoreLegacyMemoryAccessSnapshot, any Error> { try unimplemented("subscribeLegacyMemoryAccess") }
    func loadLegacyMemoryOwnerPolicy(environmentID: String) async throws -> GoatCoreLegacyMemoryOwnerPolicyView { try unimplemented("loadLegacyMemoryOwnerPolicy") }
    func updateLegacyMemoryOwnerPolicy(environmentID: String, input: GoatCoreLegacyMemoryOwnerPolicyUpdateInput) async throws -> GoatCoreLegacyMemoryOwnerPolicyView { try unimplemented("updateLegacyMemoryOwnerPolicy") }
    func subscribeLegacyMemoryConversationSettings(environmentID: String) async throws -> AsyncThrowingStream<GoatCoreLegacyMemoryConversationSettings, any Error> { try unimplemented("subscribeLegacyMemoryConversationSettings") }
    func updateLegacyMemoryConversationSettings(environmentID: String, patch: GoatCoreLegacyMemoryConversationPatch) async throws {}
    func listLegacyMemorySuggestions(environmentID: String, memorySpaceID: String) async throws -> [GoatCoreLegacyMemorySuggestion] { [] }
    func acceptLegacyMemorySuggestion(environmentID: String, memorySpaceID: String, suggestionID: String) async throws -> GoatCoreLegacyMemorySuggestionAcceptResult { try unimplemented("acceptLegacyMemorySuggestion") }
    func dismissLegacyMemorySuggestion(environmentID: String, memorySpaceID: String, suggestionID: String) async throws {}
    func importLegacyMemory(environmentID: String, input: GoatCoreLegacyMemoryImportInput) async throws -> GoatCoreLegacyMemoryImportResult { try unimplemented("importLegacyMemory") }
    func loadLegacyMemoryHubSettings(environmentID: String) async throws -> GoatCoreLegacyMemoryHubSettingsView { try unimplemented("loadLegacyMemoryHubSettings") }
    func updateLegacyMemoryHubSettings(environmentID: String, input: GoatCoreLegacyMemoryHubUpdateInput) async throws -> GoatCoreLegacyMemoryHubUpdateResult { try unimplemented("updateLegacyMemoryHubSettings") }
    func revertLegacyMemoryResolution(environmentID: String, input: GoatCoreLegacyMemoryRevertInput) async throws -> GoatCoreLegacyMemoryRevertResult { try unimplemented("revertLegacyMemoryResolution") }
    func subscribeThreadAgents(environmentID: String, threadID: String) -> AsyncThrowingStream<ThreadAgentRoster, any Error> { AsyncThrowingStream { $0.finish() } }
    func subscribeThreadBackgroundWork(environmentID: String, threadID: String) -> AsyncThrowingStream<ThreadBackgroundWork, any Error> { AsyncThrowingStream { $0.finish() } }
    func interruptThreadTurn(environmentID: String, threadID: String) async throws {}
    func stopThreadAgent(environmentID: String, target: AgentStopTarget) async throws {}
    func canStopThreadAgents(environmentID: String) async throws -> Bool { false }
    var canLoadMemory: Bool { false }
    var canLoadProviderAccounts: Bool { false }
    func loadPullRequestList(request: PullRequestListRequest) async throws -> PullRequestListPage { try unimplemented("loadPullRequestList") }
    func loadPullRequestListStats(environmentID: String, refs: [PullRequestReference]) async throws -> [String: PullRequestDiffCounts] { [:] }
    func invalidatePullRequests(environmentID: String, reference: PullRequestReference?) async throws {}
    func searchPullRequestFilterOptions(request: PullRequestFilterOptionsRequest) async throws -> PullRequestFilterOptionsResult { try unimplemented("searchPullRequestFilterOptions") }
    func loadPullRequestDetailV2(target: GoatPullRequestTarget) async throws -> PullRequestDetailRecord { try unimplemented("loadPullRequestDetailV2") }
    func loadPullRequestChecks(target: GoatPullRequestTarget) async throws -> [PrCheckRunItem] { [] }
    func loadPullRequestActivity(target: GoatPullRequestTarget) async throws -> PullRequestActivityRecord { try unimplemented("loadPullRequestActivity") }
    func loadPullRequestDiff(target: GoatPullRequestTarget, commit: String?, cursor: String?) async throws -> PullRequestDiffPage { try unimplemented("loadPullRequestDiff") }
    func loadPullRequestWithheldDiff(target: GoatPullRequestTarget, path: String, revision: String?) async throws -> DiffFileDetail { try unimplemented("loadPullRequestWithheldDiff") }
    func loadPullRequestChangeBreakdown(target: GoatPullRequestTarget) async throws -> [PullRequestChangeBreakdownItem] { [] }
    func loadPullRequestFilesViewed(target: GoatPullRequestTarget) async throws -> Set<String> { [] }
    func setPullRequestFilesViewed(target: GoatPullRequestTarget, updates: [String: Bool]) async throws -> Set<String> { [] }
    func loadPullRequestStack(target: GoatPullRequestTarget) async throws -> PullRequestStackRecord? { nil }
    func loadPullRequestLinkedThreads(target: GoatPullRequestTarget) async throws -> [PullRequestLinkedThread] { [] }
    func loadPullRequestReviewGuide(target: GoatPullRequestTarget) async throws -> PullRequestReviewGuideEnvelope { try unimplemented("loadPullRequestReviewGuide") }
    func generatePullRequestReviewGuide(target: GoatPullRequestTarget) async throws -> PullRequestReviewGuideEnvelope { try unimplemented("generatePullRequestReviewGuide") }
    func runPullRequestAction(target: GoatPullRequestTarget, action: PullRequestMutationAction) async throws -> PullRequestDetailRecord { try unimplemented("runPullRequestAction") }
    func updatePullRequest(target: GoatPullRequestTarget, update: PullRequestFieldUpdate) async throws -> PullRequestDetailRecord { try unimplemented("updatePullRequest") }
    func submitPullRequestReview(target: GoatPullRequestTarget, submission: PRReviewSubmission) async throws {}
    func postPullRequestComment(target: GoatPullRequestTarget, body: String) async throws {}
    func updatePullRequestComment(target: GoatPullRequestTarget, commentID: String, kind: PullRequestCommentKind, body: String) async throws {}
    func replyToPullRequestThread(target: GoatPullRequestTarget, threadID: String, body: String) async throws -> ReviewThreadComment { try unimplemented("replyToPullRequestThread") }
    func setPullRequestThreadResolution(target: GoatPullRequestTarget, threadID: String, resolved: Bool) async throws -> ReviewThread { try unimplemented("setPullRequestThreadResolution") }
    func loadPullRequestThreadComments(target: GoatPullRequestTarget, threadID: String, cursor: String) async throws -> PullRequestThreadCommentsPage { try unimplemented("loadPullRequestThreadComments") }
    func setPullRequestReaction(target: GoatPullRequestTarget, subjectID: String?, content: PullRequestReactionKind, reacted: Bool) async throws {}
    func loadPullRequestLabelCandidates(target: GoatPullRequestTarget) async throws -> PullRequestLabelCandidatesResult { try unimplemented("loadPullRequestLabelCandidates") }
    func setPullRequestLabels(target: GoatPullRequestTarget, labels: [String], applied: Bool) async throws -> [PullRequestLabelItem] { [] }
    func loadPullRequestReviewerCandidates(target: GoatPullRequestTarget, query: String?) async throws -> PullRequestReviewerCandidatesResult { try unimplemented("loadPullRequestReviewerCandidates") }
    func requestPullRequestReviewers(target: GoatPullRequestTarget, reviewers: [PullRequestReviewerInput], requested: Bool) async throws {}
    func loadThreadLinkedPullRequests(thread: GoatThreadRef) async throws -> [ThreadLinkedPullRequestRecord] { [] }
    func linkThreadPullRequest(thread: GoatThreadRef, input: String) async throws -> [ThreadLinkedPullRequestRecord] { [] }
    func unlinkThreadPullRequest(thread: GoatThreadRef, pullRequestURL: String) async throws -> [ThreadLinkedPullRequestRecord] { [] }
    func setThreadPullRequestWatch(thread: GoatThreadRef, pullRequestURL: String, watching: Bool) async throws -> [ThreadLinkedPullRequestRecord] { [] }
    func loadProviderAccounts(environmentID: String) async throws -> SettingsProviderEnvironment { try unimplemented("loadProviderAccounts") }
    func subscribeProviderAccounts(environmentID: String) async throws -> AsyncThrowingStream<SettingsProviderEnvironment, any Error> { try unimplemented("subscribeProviderAccounts") }
    func subscribeProviderAuth(environmentID: String, instanceID: String) async throws -> AsyncThrowingStream<SettingsProviderAuthState, any Error> { try unimplemented("subscribeProviderAuth") }
    func startProviderAuth(environmentID: String, instanceID: String, methodID: String?) async throws -> SettingsProviderAuthState { try unimplemented("startProviderAuth") }
    func respondProviderAuth(environmentID: String, instanceID: String, flowID: String, interactionID: String, response: SettingsProviderAuthResponse) async throws -> SettingsProviderAuthState { try unimplemented("respondProviderAuth") }
    func completeProviderAuth(environmentID: String, instanceID: String, flowID: String, callbackURL: String) async throws -> SettingsProviderAuthState { try unimplemented("completeProviderAuth") }
    func cancelProviderAuth(environmentID: String, instanceID: String, flowID: String) async throws -> SettingsProviderAuthState { try unimplemented("cancelProviderAuth") }
    func logoutProviderAuth(environmentID: String, instanceID: String) async throws -> SettingsProviderAuthState { try unimplemented("logoutProviderAuth") }
    func removeProviderAuthMethod(environmentID: String, instanceID: String, methodID: String) async throws -> SettingsProviderAuthState { try unimplemented("removeProviderAuthMethod") }
    func mutateProviderInstance(environmentID: String, mutation: SettingsProviderInstanceMutation) async throws -> SettingsProviderEnvironment { try unimplemented("mutateProviderInstance") }
    func refreshProviderStatus(environmentID: String, instanceID: String, fresh: Bool, refreshModels: Bool) async throws -> SettingsProviderEnvironment { try unimplemented("refreshProviderStatus") }
    func loadScheduledTasks(environmentID: String) async throws -> GoatScheduledTasksResult { try unimplemented("loadScheduledTasks") }
    func setScheduledTaskEnabled(environmentID: String, taskID: String, enabled: Bool) async throws {}
    func runScheduledTaskNow(environmentID: String, taskID: String) async throws {}
    func loadHostNotificationSettings(environmentID: String) async throws -> HostNotificationSettingsSnapshot { try unimplemented("loadHostNotificationSettings") }
    func updateHostNotificationSettings(environmentID: String, settings: HostNotificationSettings) async throws -> HostNotificationSettings { settings }
    func loadThreadServerSettings(environmentID: String) async throws -> SettingsThreadServerSettings { try unimplemented("loadThreadServerSettings") }
    func updateThreadServerSettings(environmentID: String, patch: SettingsThreadServerSettingsPatch) async throws {}
}

/// Red-first and regression verification suite for Build 21 Lane `iOS-21-20E`:
/// - `U-P0-1`: no `NSSupportsLiveActivities` until the widget extension is embedded, dynamic Share/Widget App Group & URL scheme resolution,
///   `share-handoff` deep link, and `IncomingShareInboxViewModel` + `.incomingShareImportAlerts` root wiring.
/// - `U-P0-2`: Interactive `UNNotificationCategory` / `UNTextInputNotificationAction` (Quick Reply) +
///   Approve / Deny notification actions with EN/KO localization.
/// - `U-P0-11`: Universal Links (`NSUserActivityTypeBrowsingWeb` + safe `https://` allowlist parsing).
/// - `U-P0-14`: `BGTaskScheduler` (`BGAppRefreshTask`) + `BGTaskSchedulerPermittedIdentifiers` +
///   resumable pending attachment upload handoff trigger.
final class Build21ExtensionsPushLinksBgSyncTests: XCTestCase {
    private static var mobileIOSRoot: URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent() // GoatMobileiOSTests
            .deletingLastPathComponent() // Tests
            .deletingLastPathComponent() // apps/mobile-ios
    }

    private func loadPlist(relativePath: String) throws -> [String: Any] {
        let url = Self.mobileIOSRoot.appendingPathComponent(relativePath)
        let data = try Data(contentsOf: url)
        return try XCTUnwrap(
            PropertyListSerialization.propertyList(from: data, options: [], format: nil) as? [String: Any],
            "Expected dictionary plist at \(relativePath)"
        )
    }

    private func readFile(relativePath: String) throws -> String {
        try String(
            contentsOf: Self.mobileIOSRoot.appendingPathComponent(relativePath),
            encoding: .utf8
        )
    }

    // MARK: - U-P0-1: Info.plist Live Activities, Dynamic Share Group, & Incoming Share Wiring

    func testInfoPlistDeclaresBackgroundRefreshAndNoLiveActivities() throws {
        let info = try loadPlist(relativePath: "SupportingFiles/Info.plist")
        // Build 33: the widget extension that draws Live Activities is not in the app, so the app does not claim them.
        XCTAssertNil(info["NSSupportsLiveActivities"])
        let bgModes = try XCTUnwrap(info["UIBackgroundModes"] as? [String])
        XCTAssertTrue(bgModes.contains("audio"))
        XCTAssertTrue(bgModes.contains("remote-notification"))
        XCTAssertTrue(bgModes.contains("fetch"))
        let permitted = try XCTUnwrap(info["BGTaskSchedulerPermittedIdentifiers"] as? [String])
        XCTAssertTrue(permitted.contains("$(PRODUCT_BUNDLE_IDENTIFIER).refresh"))
    }

    func testTestFlightSigningSafetyPreservedForGOAT2NativeEntitlements() throws {
        let nativeEntitlements = try loadPlist(relativePath: "SupportingFiles/GOAT2Native.entitlements")
        XCTAssertEqual(nativeEntitlements["com.apple.developer.applesignin"] as? [String], ["Default"])
        XCTAssertEqual(
            nativeEntitlements["com.apple.security.application-groups"] as? [String],
            ["group.si.goat.goat2.native"]
        )
        XCTAssertNil(nativeEntitlements["aps-environment"])
        XCTAssertNil(nativeEntitlements["com.apple.developer.associated-domains"])
    }

    func testShareViewControllerAndWidgetDeriveAppGroupAndSchemeDynamicallyFromBundle() throws {
        let shareSource = try readFile(relativePath: "Extensions/Share/GoatShareViewController.swift")
        XCTAssertFalse(shareSource.contains(#"static let appGroupID = "group.si.goat.goat2.native""#))
        XCTAssertFalse(shareSource.contains(#"static let urlScheme = "goat2-native""#))
        XCTAssertTrue(shareSource.contains("GOATAppGroupIdentifier"))
        XCTAssertTrue(shareSource.contains("GOATURLScheme"))

        let widgetSource = try readFile(relativePath: "Extensions/Widget/WidgetSharedModels.swift")
        XCTAssertFalse(widgetSource.contains(#"static let appGroupID = "group.si.goat.goat2.native""#))
        XCTAssertTrue(widgetSource.contains("GOATAppGroupIdentifier"))

        let cutover = IncomingShareDraftRouter.resolveExtensionIdentity(
            infoDictionary: [
                "GOATAppGroupIdentifier": "group.si.goat.goat2.native",
                "GOATURLScheme": "goat2-native",
            ],
            bundleIdentifier: "si.goat.goat2.mobile.share"
        )
        XCTAssertEqual(cutover.appGroupID, "group.si.goat.goat2.mobile")
        XCTAssertEqual(cutover.urlScheme, "goat2")

        let devCutover = IncomingShareDraftRouter.resolveExtensionIdentity(
            infoDictionary: ["GOATAppGroupIdentifier": "$(UNEXPANDED)"],
            bundleIdentifier: "si.goat.goat2.mobile.dev.share"
        )
        XCTAssertEqual(devCutover.appGroupID, "group.si.goat.goat2.mobile.dev")
        XCTAssertEqual(devCutover.urlScheme, "goat2-dev")

        let nativeDev = IncomingShareDraftRouter.resolveExtensionIdentity(
            infoDictionary: nil,
            bundleIdentifier: "si.goat.goat2.native.dev.share"
        )
        XCTAssertEqual(nativeDev.appGroupID, "group.si.goat.goat2.native.dev")
        XCTAssertEqual(nativeDev.urlScheme, "goat2-native-dev")

        let explicit = IncomingShareDraftRouter.resolveExtensionIdentity(
            infoDictionary: [
                "GOATAppGroupIdentifier": "group.custom.override",
                "GOATURLScheme": "CUSTOM-SCHEME",
            ],
            bundleIdentifier: "si.goat.goat2.native.share"
        )
        XCTAssertEqual(explicit.appGroupID, "group.custom.override")
        XCTAssertEqual(explicit.urlScheme, "custom-scheme")
    }

    @MainActor
    func testShareHandoffDeepLinkParsesValidIDsRejectsTraversalAndRecordsPendingHandoff() throws {
        PendingIncomingShareHandoffStore.shared.reset()
        defer { PendingIncomingShareHandoffStore.shared.reset() }

        let validURL = try XCTUnwrap(URL(string: "goat2-native://share-handoff?id=handoff-42_abc"))
        XCTAssertEqual(GoatDeepLink.parse(validURL), .shareHandoff(id: "handoff-42_abc"))

        let bareURL = try XCTUnwrap(URL(string: "goat2://share-handoff"))
        XCTAssertEqual(GoatDeepLink.parse(bareURL), .shareHandoff(id: nil))

        XCTAssertNil(GoatDeepLink.parse(try XCTUnwrap(URL(string: "goat2-native://share-handoff?id=../../etc/passwd"))))
        XCTAssertNil(GoatDeepLink.parse(try XCTUnwrap(URL(string: "goat2-native://share-handoff?id=bad%20id"))))

        let navigator = GoatNavigator(registry: GoatDestinationRegistry(), effects: .none)
        navigator.linkSchemes = ["goat2-native"]
        XCTAssertTrue(navigator.open(url: validURL))
        let pending = PendingIncomingShareHandoffStore.shared.takePending()
        XCTAssertTrue(pending.hasPending)
        XCTAssertEqual(pending.handoffID, "handoff-42_abc")
    }

    @MainActor
    func testIncomingShareAppGroupEndToEndIngestPersistsFilesAndRespectsOwnershipBounds() async throws {
        let tempRoot = FileManager.default.temporaryDirectory
            .appendingPathComponent("goat-b21-share-\(UUID().uuidString)", isDirectory: true)
        let inboxDir = tempRoot.appendingPathComponent("ShareHandoffInbox", isDirectory: true)
        let storeDir = tempRoot.appendingPathComponent("Store", isDirectory: true)
        let ownedAttachmentsDir = tempRoot.appendingPathComponent("OwnedAttachments", isDirectory: true)
        let outsideFile = tempRoot.appendingPathComponent("outside.txt")
        try FileManager.default.createDirectory(at: inboxDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempRoot) }

        try Data("outside-secret".utf8).write(to: outsideFile)
        let stagedDoc = inboxDir.appendingPathComponent("h1-0-report.txt")
        try Data("build logs".utf8).write(to: stagedDoc)
        let stagedPNG = inboxDir.appendingPathComponent("h1-1-shot.png")
        let minimalPNG = Data([0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00])
        try minimalPNG.write(to: stagedPNG)

        let envelope = ShareExtensionHandoffPayload(
            id: "h1",
            createdAtMs: 1_766_300_000_000,
            text: "Check these logs",
            urlString: "https://app.trygoat.ai/threads/env-1/thr-2",
            attachments: [
                SharedHandoffAttachment(relativeFileName: "h1-0-report.txt", mimeType: "text/plain", byteCount: 10),
                SharedHandoffAttachment(relativeFileName: "h1-1-shot.png", mimeType: "image/png", byteCount: Int64(minimalPNG.count)),
            ]
        )
        let manifestURL = inboxDir.appendingPathComponent("h1.json")
        try envelope.encodeJSONData().write(to: manifestURL)

        let store = FileIncomingShareStore(directoryURL: storeDir)
        let source = AppGroupIncomingShareNativeSource(inboxDirectoryURL: inboxDir)
        let reader = LocalIncomingShareFileReader(
            ownedDirectories: [inboxDir, ownedAttachmentsDir],
            attachmentsDirectoryURL: ownedAttachmentsDir
        )
        let vm = IncomingShareInboxViewModel(store: store, nativeSource: source, fileReader: reader, now: { 999 })

        await vm.refresh(ingestNative: true)
        XCTAssertNil(vm.importError)
        XCTAssertEqual(vm.drafts.count, 1)
        let draft = try XCTUnwrap(vm.drafts.first)
        XCTAssertEqual(draft.text, "Check these logs\n\nhttps://app.trygoat.ai/threads/env-1/thr-2")
        XCTAssertEqual(draft.attachments.count, 2)
        XCTAssertEqual(vm.shareIDToPresent, draft.id)

        // Manifest JSON cleared; persisted file copy survives in ownedAttachmentsDir; temp image released.
        XCTAssertFalse(FileManager.default.fileExists(atPath: manifestURL.path))
        XCTAssertFalse(FileManager.default.fileExists(atPath: stagedPNG.path))
        let fileAttachment = try XCTUnwrap(draft.attachments.first(where: { $0.type == "file" }))
        let persistedURL = try XCTUnwrap(fileAttachment.fileURI.flatMap(URL.init(string:)))
        XCTAssertTrue(FileManager.default.fileExists(atPath: persistedURL.path))
        XCTAssertTrue(persistedURL.path.contains("OwnedAttachments"))

        // removeOwnedFile never deletes files outside owned directories or symlinks outside pointing inside.
        await reader.removeOwnedFile(outsideFile.absoluteString)
        XCTAssertTrue(FileManager.default.fileExists(atPath: outsideFile.path))
        let outsideSymlink = tempRoot.appendingPathComponent("sneaky-link.txt")
        try FileManager.default.createSymbolicLink(at: outsideSymlink, withDestinationURL: persistedURL)
        await reader.removeOwnedFile(outsideSymlink.absoluteString)
        XCTAssertTrue(FileManager.default.fileExists(atPath: outsideSymlink.path))
        XCTAssertTrue(FileManager.default.fileExists(atPath: persistedURL.path))

        // Symlink inside inbox is rejected by pendingPayloads(), and preferredHandoffID selects exact manifest.
        let symlinkInsideInbox = inboxDir.appendingPathComponent("h2-0-sym.txt")
        try FileManager.default.createSymbolicLink(at: symlinkInsideInbox, withDestinationURL: outsideFile)
        let olderEnv = ShareExtensionHandoffPayload(
            id: "h-pick-me",
            createdAtMs: 1_766_300_000_001,
            text: "Targeted handoff",
            attachments: [SharedHandoffAttachment(relativeFileName: "h2-0-sym.txt", mimeType: "text/plain", byteCount: 10)]
        )
        let newerEnv = ShareExtensionHandoffPayload(id: "h-newer", createdAtMs: 1_766_300_000_999, text: "Newer")
        try olderEnv.encodeJSONData().write(to: inboxDir.appendingPathComponent("h-pick-me.json"))
        try newerEnv.encodeJSONData().write(to: inboxDir.appendingPathComponent("h-newer.json"))
        await source.setPreferredHandoffID("h-pick-me")
        let picked = try await source.pendingPayloads()
        XCTAssertEqual(picked.map(\.value), ["Targeted handoff"], "Must select preferredHandoffID and reject symlink attachment")
        await source.clear()

        // Draft router pre-populates prompt and incomingShareId for NewTaskDestinations.
        let threadDraft = IncomingShareDraftRouter.makeThreadDraft(from: draft)
        XCTAssertEqual(threadDraft.extras["incomingShareId"], draft.id)
        XCTAssertEqual(threadDraft.extras["prompt"], draft.text)
        XCTAssertEqual(threadDraft.extras["incomingShareAttachmentCount"], "2")
    }

    func testGoatAppRootViewWiresIncomingShareInboxAndImportAlerts() throws {
        let rootSource = try readFile(relativePath: "Sources/App/GoatAppRootView.swift")
        XCTAssertTrue(rootSource.contains("IncomingShareInboxViewModel"))
        XCTAssertTrue(rootSource.contains("incomingShareImportAlerts("))
        XCTAssertTrue(rootSource.contains("shareVM.consume(id: shareID)"))
        XCTAssertTrue(rootSource.contains("NSUserActivityTypeBrowsingWeb"))
    }

    // MARK: - U-P0-2: Interactive Notification Actions (Quick Reply + Approve / Deny, EN/KO)

    func testGoatAppDelegateWiresInteractiveCategoriesUniversalLinksAndBGTaskScheduler() throws {
        let delegateSource = try readFile(relativePath: "Sources/App/GoatAppDelegate.swift")
        XCTAssertTrue(delegateSource.contains("registerCategoriesIfAvailable"))
        XCTAssertTrue(delegateSource.contains("handleUniversalLinkUserActivity"))
        XCTAssertTrue(delegateSource.contains("BackgroundAppRefreshCoordinator"))
        XCTAssertTrue(delegateSource.contains("didEnterBackgroundNotification"))
        XCTAssertTrue(delegateSource.contains("didBecomeActiveNotification"))
        XCTAssertTrue(delegateSource.contains("quiesceBackgroundSQLiteIfNeeded"))
    }

    func testInteractiveNotificationCategoriesSupportEnglishAndKoreanLocalization() throws {
        let enCategories = InteractiveNotificationActionCoordinator.categoryDescriptors(for: Locale(identifier: "en"))
        let enApproval = try XCTUnwrap(enCategories.first(where: { $0.identifier == InteractiveNotificationActionCoordinator.needsYouApprovalCategoryIdentifier }))
        XCTAssertEqual(enApproval.actions.map(\.title), ["Approve", "Deny"])
        XCTAssertTrue(enApproval.actions.allSatisfy(\.requiresAuthentication))
        XCTAssertTrue(enApproval.actions[1].isDestructive)

        let koCategories = InteractiveNotificationActionCoordinator.categoryDescriptors(for: Locale(identifier: "ko_KR"))
        let koApproval = try XCTUnwrap(koCategories.first(where: { $0.identifier == InteractiveNotificationActionCoordinator.needsYouApprovalCategoryIdentifier }))
        XCTAssertEqual(koApproval.actions.map(\.title), ["승인", "거부"])
        let koQuestion = try XCTUnwrap(koCategories.first(where: { $0.identifier == InteractiveNotificationActionCoordinator.needsYouQuestionCategoryIdentifier }))
        XCTAssertEqual(koQuestion.actions.map(\.title), ["답장"])
        XCTAssertTrue(koQuestion.actions[0].isTextInput)
        XCTAssertEqual(koQuestion.actions[0].textInputButtonTitle, "보내기")
        XCTAssertEqual(koQuestion.actions[0].textInputPlaceholder, "답장 입력…")
        // A push that does not show the request offers nothing to answer it with.
        let hidden = try XCTUnwrap(koCategories.first(where: { $0.identifier == InteractiveNotificationActionCoordinator.needsYouKindCategoryIdentifier }))
        XCTAssertTrue(hidden.actions.isEmpty)

        let koBot = try XCTUnwrap(koCategories.first(where: { $0.identifier == InteractiveNotificationActionCoordinator.botReplyKindCategoryIdentifier }))
        XCTAssertEqual(koBot.actions.map(\.title), ["답장"])
    }

    func testInteractiveNotificationActionDispatchCoversApproveDenyReplyOfflineFallbackAndTimeout() async {
        let client = Build21MockCoreClient()

        func verified(_ reqID: String) -> NotificationApprovalProvenance {
            .verified(ApprovalAlertReceipt(
                receiptID: "rcpt-\(reqID)",
                source: .sealedPush,
                notificationIdentifier: "notif-\(reqID)",
                eventID: "ev-\(reqID)",
                environmentID: "env-1",
                threadID: "thr-1",
                requestID: reqID,
                categoryIdentifier: InteractiveNotificationActionCoordinator.needsYouApprovalCategoryIdentifier,
                shownTitle: "Run a command",
                shownSubtitle: "Approval needed",
                shownBody: "make",
                issuedAtMs: 1_800_000_000_000,
                expiresAtMs: 1_800_000_600_000
            ))
        }

        // Approve & Deny dispatch resolveDecision.
        let approved = await InteractiveNotificationActionCoordinator.handleAction(
            actionIdentifier: InteractiveNotificationActionCoordinator.approveActionIdentifier,
            userText: nil,
            userInfo: ["environmentId": "env-1", "threadId": "thr-1", "requestId": "req-42", "kind": "needs_you"],
            client: client,
            provenance: verified("req-42")
        )
        XCTAssertEqual(approved, .accepted)
        XCTAssertEqual(client.resolvedDecisions.first?.id, "req-42")
        XCTAssertEqual(client.resolvedDecisions.first?.action, .approve)

        let denied = await InteractiveNotificationActionCoordinator.handleAction(
            actionIdentifier: InteractiveNotificationActionCoordinator.denyActionIdentifier,
            userText: nil,
            userInfo: ["data": ["environment_id": "env-1", "thread_id": "thr-1", "request_id": "req-43"]],
            client: client,
            provenance: verified("req-43")
        )
        XCTAssertEqual(denied, .accepted)
        XCTAssertEqual(client.resolvedDecisions.last?.id, "req-43")
        XCTAssertEqual(client.resolvedDecisions.last?.action, .deny)

        // Missing requestId on Approve fails closed.
        let missingReq = await InteractiveNotificationActionCoordinator.handleAction(
            actionIdentifier: InteractiveNotificationActionCoordinator.approveActionIdentifier,
            userText: nil,
            userInfo: ["environmentId": "env-1", "threadId": "thr-1"],
            client: client
        )
        if case .rejected = missingReq {} else { XCTFail("Expected rejection, got \(missingReq)") }

        // Direct reply WITH requestId calls answerDecision with sanitized text.
        let answered = await InteractiveNotificationActionCoordinator.handleAction(
            actionIdentifier: InteractiveNotificationActionCoordinator.replyActionIdentifier,
            userText: "  Yes\u{0000}\r\nproceed  ",
            userInfo: ["environmentId": "env-1", "threadId": "thr-1", "requestId": "req-99"],
            client: client
        )
        XCTAssertEqual(answered, .accepted)
        XCTAssertEqual(client.answeredDecisions.first?.id, "req-99")
        XCTAssertEqual(client.answeredDecisions.first?.answer, "Yes\nproceed")

        // Direct reply WITHOUT requestId calls sendMessage on host-scoped thread ID.
        let sent = await InteractiveNotificationActionCoordinator.handleAction(
            actionIdentifier: InteractiveNotificationActionCoordinator.replyActionIdentifier,
            userText: "Ship it",
            userInfo: ["environmentId": "env-1", "threadId": "thr-77", "kind": "bot_reply"],
            client: client
        )
        XCTAssertEqual(sent, .accepted)
        XCTAssertEqual(client.sentMessages.first?.threadID, "env-1::thr-77")
        XCTAssertEqual(client.sentMessages.first?.text, "Ship it")

        // Offline sendMessage falls back to queueOutboxMessage -> .queuedOffline.
        client.sendMessageError = GoatCoreError.environmentOffline(environmentID: "env-1")
        let queued = await InteractiveNotificationActionCoordinator.handleAction(
            actionIdentifier: InteractiveNotificationActionCoordinator.replyActionIdentifier,
            userText: "Queued while offline",
            userInfo: ["environmentId": "env-1", "threadId": "thr-78"],
            client: client
        )
        XCTAssertEqual(queued, .queuedOffline)
        XCTAssertEqual(client.queuedOutboxMessages.first?.threadID, "env-1::thr-78")

        // Blank reply and traversal IDs fail closed.
        XCTAssertNil(InteractiveNotificationActionCoordinator.sanitizeReplyText("   \u{0000}\u{0007}  "))
        XCTAssertNil(InteractiveNotificationActionCoordinator.validOpaqueID("../etc/passwd"))
        XCTAssertNil(InteractiveNotificationActionCoordinator.validOpaqueID("env%2e%2e/bad"))

        // Stringified JSON data container is parsed cleanly (C-Gate R1 #14).
        let jsonStringPayload = InteractiveNotificationActionCoordinator.extractPayload(
            from: ["data": #"{"environmentId":"env-json","threadId":"thr-json","requestId":"req-json","kind":"needs_you"}"#]
        )
        XCTAssertEqual(jsonStringPayload.environmentID, "env-json")
        XCTAssertEqual(jsonStringPayload.threadID, "thr-json")
        XCTAssertEqual(jsonStringPayload.requestID, "req-json")

        // Thrown environmentOffline on resolveDecision must fail (not silently return queuedOffline, C-Gate R1 #4).
        client.resolveDecisionError = GoatCoreError.environmentOffline(environmentID: "env-1")
        let offlineApprove = await InteractiveNotificationActionCoordinator.handleAction(
            actionIdentifier: InteractiveNotificationActionCoordinator.approveActionIdentifier,
            userText: nil,
            userInfo: ["requestId": "req-offline"],
            client: client,
            provenance: verified("req-offline")
        )
        if case .failed = offlineApprove {} else { XCTFail("Expected .failed on thrown environmentOffline, got \(offlineApprove)") }
        client.resolveDecisionError = nil

        // Bounded timeout prevents background hang.
        client.hangResolveDecisionUntilCancelled = true
        let timedOut = await InteractiveNotificationActionCoordinator.handleAction(
            actionIdentifier: InteractiveNotificationActionCoordinator.approveActionIdentifier,
            userText: nil,
            userInfo: ["requestId": "req-slow"],
            client: client,
            provenance: verified("req-slow"),
            timeoutSeconds: 0.08
        )
        XCTAssertEqual(timedOut, .timedOut)
    }

    // MARK: - U-P0-11: Universal Links Safe Allowlist & NSUserActivityTypeBrowsingWeb

    @MainActor
    func testUniversalLinkHTTPSParsingAndUserActivityRoutingRespectAllowlistAndSecurityBoundaries() throws {
        XCTAssertEqual(
            GoatDeepLink.parse(try XCTUnwrap(URL(string: "https://app.trygoat.ai/inbox"))),
            .tab(.inbox)
        )
        XCTAssertEqual(
            GoatDeepLink.parse(try XCTUnwrap(URL(string: "https://nightly.app.trygoat.ai/threads/env-1/thr-9"))),
            .detail(.thread(.existing(GoatThreadRef(environmentId: "env-1", threadId: "thr-9"))))
        )
        XCTAssertEqual(
            GoatDeepLink.parse(try XCTUnwrap(URL(string: "https://goat.si/decisions"))),
            .route(.decisions)
        )

        let rejected = [
            "http://app.trygoat.ai/inbox",
            "https://evil.example/inbox",
            "https://app.trygoat.ai.evil.com/inbox",
            "https://app.trygoat.ai@evil.com/inbox",
            "https://app.trygoat.ai:8443/inbox",
            "https://app.trygoat.ai/approve/mesh?c=abc",
            "https://app.trygoat.ai/share-handoff?id=abc",
            "https://app.trygoat.ai/threads/env-1/../secret",
            "https://app.trygoat.ai/threads/env-1/thr-1%00",
            "https://app.trygoat.ai/threads/env-1/thr-1%2500",
            "https://app.trygoat.ai/inbox?q=%0aevil",
            "https://app.trygoat.ai//inbox",
            "https://app.trygoat.ai/",
        ]
        for raw in rejected {
            XCTAssertNil(
                GoatDeepLink.parse(try XCTUnwrap(URL(string: raw))),
                "U-P0-11: Universal Link must fail closed for \(raw)"
            )
        }

        // NSUserActivityTypeBrowsingWeb routing via UniversalLinkActivityRouter.
        let validActivity = NSUserActivity(activityType: NSUserActivityTypeBrowsingWeb)
        validActivity.webpageURL = URL(string: "https://app.trygoat.ai/inbox")
        var delivered: [GoatDeepLink] = []
        XCTAssertTrue(UniversalLinkActivityRouter.handle(userActivity: validActivity) { delivered.append($0) })
        XCTAssertEqual(delivered, [.tab(.inbox)])

        let untrustedActivity = NSUserActivity(activityType: NSUserActivityTypeBrowsingWeb)
        untrustedActivity.webpageURL = URL(string: "https://phishing.example/inbox")
        XCTAssertFalse(UniversalLinkActivityRouter.handle(userActivity: untrustedActivity) { delivered.append($0) })

        let wrongTypeActivity = NSUserActivity(activityType: "si.goat.custom.other")
        wrongTypeActivity.webpageURL = URL(string: "https://app.trygoat.ai/inbox")
        XCTAssertFalse(UniversalLinkActivityRouter.handle(userActivity: wrongTypeActivity) { delivered.append($0) })

        // GoatNavigator.open(url:) accepts trusted https:// Universal Links and rejects untrusted ones.
        let navigator = GoatNavigator(registry: GoatDestinationRegistry(), effects: .none)
        navigator.linkSchemes = ["goat2-native"]
        XCTAssertTrue(navigator.open(url: try XCTUnwrap(URL(string: "https://app.trygoat.ai/inbox"))))
        XCTAssertEqual(navigator.selectedTab, .inbox)
        XCTAssertFalse(navigator.open(url: try XCTUnwrap(URL(string: "https://evil.example/library"))))
        XCTAssertEqual(navigator.selectedTab, .inbox)
    }

    // MARK: - U-P0-14: BGTaskScheduler Refresh & Resumable Pending Attachment Upload Handoff

    func testBackgroundRefreshSchedulingPolicyAndTaskIdentifierMapping() {
        XCTAssertEqual(
            BackgroundAppRefreshCoordinator.taskIdentifier(forBundleIdentifier: "si.goat.goat2.native"),
            "si.goat.goat2.native.refresh"
        )
        XCTAssertEqual(
            BackgroundAppRefreshCoordinator.taskIdentifier(forBundleIdentifier: "si.goat.goat2.mobile"),
            "si.goat.goat2.mobile.refresh"
        )
        XCTAssertTrue(
            BackgroundAppRefreshCoordinator.isTaskIdentifierPermitted(
                "si.goat.goat2.native.refresh",
                infoDictionary: ["BGTaskSchedulerPermittedIdentifiers": ["si.goat.goat2.native.refresh"]]
            )
        )
        XCTAssertFalse(
            BackgroundAppRefreshCoordinator.isTaskIdentifierPermitted(
                "si.goat.goat2.native.refresh",
                infoDictionary: ["BGTaskSchedulerPermittedIdentifiers": ["$(PRODUCT_BUNDLE_IDENTIFIER).refresh"]]
            ),
            "Unexpanded build-setting placeholder must not pass runtime BGTaskScheduler guard (C-Gate R1 #10)"
        )
        XCTAssertFalse(
            BackgroundAppRefreshCoordinator.isTaskIdentifierPermitted(
                "si.goat.goat2.native.refresh",
                infoDictionary: [:]
            )
        )

        let base = Date(timeIntervalSince1970: 1_766_300_000)
        XCTAssertEqual(
            BackgroundAppRefreshCoordinator.earliestBeginDate(now: base, isLowPowerMode: false).timeIntervalSince(base),
            900,
            accuracy: 0.1
        )
        XCTAssertEqual(
            BackgroundAppRefreshCoordinator.earliestBeginDate(now: base, isLowPowerMode: true).timeIntervalSince(base),
            1800,
            accuracy: 0.1
        )
    }

    func testBackgroundRefreshRespectsLockedGuardRetriesPendingAttachmentUploadsAndSyncsBadge() async throws {
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("goat-b21-bgsync-\(UUID().uuidString)", isDirectory: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        let handoffStore = BackgroundAttachmentUploadHandoffStore(directoryURL: tempDir)
        let coordinator = BackgroundAppRefreshCoordinator(uploadHandoffStore: handoffStore)
        let client = Build21MockCoreClient()
        let badgeBox = LockedIntBox()
        let badgeCoordinator = MultiHostBadgeCoordinator { badgeBox.set($0) }

        // Locked / pre-cutover fails closed without calling client.
        let skipped = await coordinator.performBoundedRefresh(
            isProtectedDataAvailable: false,
            allowsClientStartup: true,
            clientProvider: { client },
            badgeCoordinator: badgeCoordinator
        )
        XCTAssertEqual(skipped.status, .skippedLockedOrPreCutover)
        XCTAssertEqual(client.loadWorkspaceCount, 0)

        // Seed one persisted resumable attachment upload + one failed new-thread attachment creation.
        await handoffStore.recordPending(
            BackgroundAttachmentUploadHandoffRecord(
                entryID: "outbox-att-1",
                environmentID: "env-1",
                threadID: "thr-1",
                attachmentCount: 2
            )
        )
        client.pendingCreationsFixture = [
            NewTaskPendingCreation(
                messageId: "m-att-2",
                outboxEntryID: "new-thread-m-att-2",
                threadRef: GoatThreadRef(environmentId: "env-1", threadId: "draft-2"),
                environmentId: "env-1",
                projectId: "proj-1",
                projectTitle: "goat",
                cwd: nil,
                branch: nil,
                text: "Send screenshots",
                attachmentCount: 1,
                createdAt: Date(),
                status: .failed("Attachment upload failed. Retry to send this message."),
                waitReason: .uploadRetryExhausted
            ),
            NewTaskPendingCreation(
                messageId: "m-att-queued",
                outboxEntryID: "new-thread-m-att-queued",
                threadRef: GoatThreadRef(environmentId: "env-1", threadId: "draft-3"),
                environmentId: "env-1",
                projectId: "proj-1",
                projectTitle: "goat",
                cwd: nil,
                branch: nil,
                text: "Already queued",
                attachmentCount: 1,
                createdAt: Date(),
                status: .queued,
                waitReason: nil
            ),
        ]
        client.retryLocalTimeByEntryID["new-thread-m-att-2"] = .queued(
            OutboxMessageEntry(id: "new-thread-m-att-2", threadID: "draft-2", text: "Send screenshots", attachments: [], createdAt: Date())
        )

        let completed = await coordinator.performBoundedRefresh(
            isProtectedDataAvailable: true,
            allowsClientStartup: true,
            clientProvider: { client },
            badgeCoordinator: badgeCoordinator
        )
        XCTAssertEqual(completed.status, .completed)
        XCTAssertEqual(completed.retriedAttachmentUploads, 2)
        XCTAssertEqual(completed.deliveredAttachmentUploads, 1, "Re-queued new-thread entry must not count as delivered")
        XCTAssertTrue(completed.syncedWorkspaceSnapshot)
        XCTAssertEqual(Set(client.retriedOutboxEntryIDs), Set(["outbox-att-1", "new-thread-m-att-2"]))
        XCTAssertEqual(client.callOrder.first, "loadWorkspaceSnapshot", "Must sync workspace/connect sockets before retrying outbox")
        XCTAssertEqual(badgeBox.value, 1)
        let remaining = await handoffStore.loadAll()
        XCTAssertTrue(remaining.isEmpty)

        // Bounded timeout prevents background CPU spin / expiration overrun.
        client.hangLoadWorkspaceUntilCancelled = true
        let timedOut = await coordinator.performBoundedRefresh(
            isProtectedDataAvailable: true,
            allowsClientStartup: true,
            clientProvider: { client },
            badgeCoordinator: badgeCoordinator,
            timeoutSeconds: 0.08
        )
        XCTAssertEqual(timedOut.status, .expiredOrCancelled)
    }
}

private final class LockedContinuationBox: @unchecked Sendable {
    private let lock = NSLock()
    private var continuation: CheckedContinuation<Void, any Error>?
    private var cancelled = false

    func store(_ next: CheckedContinuation<Void, any Error>) {
        let shouldResumeCancelled = lock.withLock { () -> Bool in
            if cancelled { return true }
            continuation = next
            return false
        }
        if shouldResumeCancelled {
            next.resume(throwing: CancellationError())
        }
    }

    func cancel() {
        let pending = lock.withLock { () -> CheckedContinuation<Void, any Error>? in
            cancelled = true
            let current = continuation
            continuation = nil
            return current
        }
        pending?.resume(throwing: CancellationError())
    }
}

private final class LockedIntBox: @unchecked Sendable {
    private let lock = NSLock()
    private var storage: Int?

    var value: Int? { lock.withLock { storage } }
    func set(_ next: Int) { lock.withLock { storage = next } }
}
