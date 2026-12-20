import Foundation
import Testing
@testable import GoatMobileiOSCore

final class StubProjectOverviewClient: GoatCoreClientProtocol, @unchecked Sendable {
    private let lock = NSLock()
    var snapshot: SettingsProjectOverviewSnapshot
    var actionsFiles: [String: SettingsProjectFileResult] = [:]
    var updateCalls: [(env: String, project: String, update: SettingsProjectOverviewMemberUpdate)] = []
    var deleteCalls: [(env: String, project: String, force: Bool)] = []
    var actionsUpdateCalls: [(env: String, project: String, change: SettingsProjectOverviewActionChange)] = []
    var clearedDraftCalls: [(env: String, project: String)] = []
    var failUpdateProjectID: String?
    var failDeleteProjectID: String?
    var failDraftClear = false
    var failActionsUpdate = false
    var onLoadSnapshot: (@Sendable () async throws -> SettingsProjectOverviewSnapshot)?
    var onUpdateStart: (@Sendable (String, String, SettingsProjectOverviewMemberUpdate) async -> Void)?
    var onDeleteStart: (@Sendable (String, String) async -> Void)?

    init(snapshot: SettingsProjectOverviewSnapshot) {
        self.snapshot = snapshot
    }

    var canLoadProjectOverview: Bool { true }

    func loadProjectOverviewSnapshot() async throws -> SettingsProjectOverviewSnapshot {
        if let hook = lock.withLock({ onLoadSnapshot }) {
            return try await hook()
        }
        return lock.withLock { snapshot }
    }

    func updateProjectOverviewMember(
        environmentID: String,
        projectID: String,
        update: SettingsProjectOverviewMemberUpdate
    ) async throws {
        let (shouldFail, hook) = lock.withLock { () -> (Bool, (@Sendable (String, String, SettingsProjectOverviewMemberUpdate) async -> Void)?) in
            updateCalls.append((environmentID, projectID, update))
            return (failUpdateProjectID == projectID, onUpdateStart)
        }
        if let hook { await hook(environmentID, projectID, update) }
        if shouldFail {
            throw GoatCoreError.rpcFailure(message: "Update rejected")
        }
        lock.withLock {
            for gi in snapshot.groups.indices {
                var group = snapshot.groups[gi]
                guard let mi = group.members.firstIndex(where: { $0.environmentID == environmentID && $0.projectID == projectID }) else { continue }
                if let title = update.title {
                    group.members[mi].title = title
                    group.members[mi].hasCustomTitle = true
                }
                if let pinned = update.pinned { group.pinned = pinned }
                if let archived = update.archived { group.archived = archived }
                snapshot.groups[gi] = group
            }
        }
    }

    func deleteProjectOverviewMember(environmentID: String, projectID: String, force: Bool) async throws {
        let hook = lock.withLock { () -> (@Sendable (String, String) async -> Void)? in
            deleteCalls.append((environmentID, projectID, force))
            return onDeleteStart
        }
        if let hook { await hook(environmentID, projectID) }
        let shouldFail = lock.withLock { failDeleteProjectID == projectID }
        if shouldFail {
            throw GoatCoreError.rpcFailure(message: "Delete rejected")
        }
        lock.withLock {
            for gi in snapshot.groups.indices.reversed() {
                var group = snapshot.groups[gi]
                group.members.removeAll { $0.environmentID == environmentID && $0.projectID == projectID }
                if group.members.isEmpty { snapshot.groups.remove(at: gi) } else { snapshot.groups[gi] = group }
            }
        }
    }

    func loadProjectOverviewActionsFile(environmentID: String, workspaceRoot: String) async throws -> SettingsProjectFileResult {
        lock.withLock {
            actionsFiles["\(environmentID):\(workspaceRoot)"]
                ?? SettingsProjectFileResult(status: .missing, relativePath: "goat.json", setupScript: nil)
        }
    }

    func updateProjectOverviewActions(
        environmentID: String,
        projectID: String,
        change: SettingsProjectOverviewActionChange
    ) async throws {
        let shouldFail = lock.withLock { () -> Bool in
            actionsUpdateCalls.append((environmentID, projectID, change))
            return failActionsUpdate
        }
        if shouldFail { throw GoatCoreError.rpcFailure(message: "Settings write failed") }
        lock.withLock {
            for gi in snapshot.groups.indices {
                var group = snapshot.groups[gi]
                guard let mi = group.members.firstIndex(where: { $0.environmentID == environmentID && $0.projectID == projectID }) else { continue }
                group.members[mi].scriptOverride = change == .turnOff ? .override([]) : .none
                snapshot.groups[gi] = group
            }
        }
    }

    func clearProjectOverviewComposerDrafts(environmentID: String, projectID: String) async throws {
        let shouldFail = lock.withLock { () -> Bool in
            clearedDraftCalls.append((environmentID, projectID))
            return failDraftClear
        }
        if shouldFail { throw GoatCoreError.rpcFailure(message: "Draft store locked") }
    }

    // Minimal protocol stubs for unrelated GoatCoreClientProtocol requirements.
    private func unattached(_ op: String) -> GoatCoreError { .coreBindingNotAttached(operation: op) }
    func loadWorkspaceSnapshot() async throws -> WorkspaceSnapshot { throw unattached("loadWorkspaceSnapshot") }
    func selectMachine(id: String) async throws -> WorkspaceSnapshot { throw unattached("selectMachine") }
    func reconnectMachine(id: String) async throws -> MachineSummary { throw unattached("reconnectMachine") }
    func removeMachine(id: String) async throws -> WorkspaceSnapshot { throw unattached("removeMachine") }
    func pairMachine(input: PairingMethodInput) async throws -> MachineSummary { throw unattached("pairMachine") }
    func launchBotPrompt(botID: String, prompt: String, modelID: String?) async throws -> ThreadSummary { throw unattached("launchBotPrompt") }
    func searchThreads(query: ThreadSearchQuery) async throws -> ThreadPageResult { throw unattached("searchThreads") }
    func setThreadPinned(threadID: String, isPinned: Bool) async throws -> ThreadSummary { throw unattached("setThreadPinned") }
    func setThreadArchived(threadID: String, isArchived: Bool) async throws -> ThreadSummary { throw unattached("setThreadArchived") }
    func resolveDecision(decisionID: String, action: InboxDecisionAction) async throws { throw unattached("resolveDecision") }
    func answerDecision(decisionID: String, answer: String) async throws { throw unattached("answerDecision") }
    func answerDecision(decisionID: String, answers: [String: ThreadUserInputAnswer]) async throws { throw unattached("answerDecision") }
    func dismissDecisionQuestion(decisionID: String) async throws { throw unattached("dismissDecisionQuestion") }
    func loadKeptItemOutput(threadID: String, itemID: String) async throws -> String { throw unattached("loadKeptItemOutput") }
    func loadWorkspaceMedia(threadID: String, path: String) async throws -> URL { throw unattached("loadWorkspaceMedia") }
    var canLoadWorkspaceMedia: Bool { false }
    func loadThreadDetail(threadID: String, machineID: String?) async throws -> ThreadDetailSnapshot { throw unattached("loadThreadDetail") }
    func sendMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem], configuration: ComposerConfiguration?) async throws -> ThreadMessageItem { throw unattached("sendMessage") }
    func stopThreadRun(threadID: String) async throws -> ThreadDetailSnapshot { throw unattached("stopThreadRun") }
    func updateComposerConfiguration(threadID: String, configuration: ComposerConfiguration) async throws -> ComposerConfiguration { throw unattached("updateComposerConfiguration") }
    func queueOutboxMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem]) async throws -> OutboxMessageEntry { throw unattached("queueOutboxMessage") }
    func retryOutboxMessage(entryID: String) async throws -> ThreadMessageItem { throw unattached("retryOutboxMessage") }
    func cancelOutboxMessage(entryID: String) async throws { throw unattached("cancelOutboxMessage") }
    func loadLibrarySettings(identity: GoatAppIdentity) async throws -> LibrarySettingsSnapshot { throw unattached("loadLibrarySettings") }
    func updateNotificationPrivacy(_ mode: NotificationPrivacyMode) async throws -> NotificationPrivacyMode { throw unattached("updateNotificationPrivacy") }
    func updateAppearancePreference(_ preference: AppearancePreference) async throws -> AppearancePreference { throw unattached("updateAppearancePreference") }
    func clearVolatileCache() async throws -> StorageCacheBreakdown { throw unattached("clearVolatileCache") }
    func loadDiffSnapshot(threadID: String?, scope: DiffScope) async throws -> DiffSnapshot { throw unattached("loadDiffSnapshot") }
    func loadDiffFile(threadID: String?, scope: DiffScope, path: String) async throws -> DiffFileDetail { throw unattached("loadDiffFile") }
    func toggleDiffFileReviewed(threadID: String?, scope: DiffScope, path: String) async throws -> Bool { throw unattached("toggleDiffFileReviewed") }
    func loadDiffReviewComments(threadID: String?, path: String) async throws -> [PrReviewCommentItem] { throw unattached("loadDiffReviewComments") }
    func loadFilesSnapshot(threadID: String?, dirPath: String) async throws -> FilesSnapshot { throw unattached("loadFilesSnapshot") }
    func setDirectoryExpanded(threadID: String?, dirPath: String, expanded: Bool) async throws -> FilesSnapshot { throw unattached("setDirectoryExpanded") }
    func loadFilePreview(threadID: String?, path: String, startLine: Int, endLine: Int) async throws -> FilePreviewResult { throw unattached("loadFilePreview") }
    func searchFiles(threadID: String?, query: String, limit: Int) async throws -> [FileSearchMatchItem] { throw unattached("searchFiles") }
    func invalidateFilePath(threadID: String?, path: String) async throws -> FilesSnapshot { throw unattached("invalidateFilePath") }
    func loadTerminalSnapshot(threadID: String?) async throws -> TerminalSnapshot { throw unattached("loadTerminalSnapshot") }
    func selectTerminalSession(sessionID: String) async throws -> TerminalSnapshot { throw unattached("selectTerminalSession") }
    func createTerminalSession(threadID: String?, cwd: String?, title: String?) async throws -> TerminalSessionItem { throw unattached("createTerminalSession") }
    func sendTerminalInput(sessionID: String, input: String) async throws -> TerminalSessionItem { throw unattached("sendTerminalInput") }
    func clearTerminalScrollback(sessionID: String) async throws -> TerminalSessionItem { throw unattached("clearTerminalScrollback") }
    func reconnectTerminalSession(sessionID: String) async throws -> TerminalSessionItem { throw unattached("reconnectTerminalSession") }
    func closeTerminalSession(sessionID: String) async throws -> TerminalSnapshot { throw unattached("closeTerminalSession") }
    func loadPullRequests(filter: PrFilter) async throws -> PrSnapshot { throw unattached("loadPullRequests") }
    func loadPullRequestDetail(prID: String) async throws -> PrDetailItem { throw unattached("loadPullRequestDetail") }
    func setPullRequestWatched(prID: String, watched: Bool) async throws -> PrSummaryItem { throw unattached("setPullRequestWatched") }
    func performPullRequestAction(prID: String, action: PrActionKind) async throws -> PrDetailItem { throw unattached("performPullRequestAction") }
    func loadThreadReview(thread: GoatThreadRef) async throws -> ThreadReviewSnapshot { throw unattached("loadThreadReview") }
    func appendReviewCommentDraft(thread: GoatThreadRef, formattedComment: String) async throws { throw unattached("appendReviewCommentDraft") }
    func loadThreadGitStatus(thread: GoatThreadRef) async throws -> ThreadGitStatusSnapshot { throw unattached("loadThreadGitStatus") }
    func loadThreadGitBranches(thread: GoatThreadRef, cursor: String?) async throws -> ThreadGitBranchPage { throw unattached("loadThreadGitBranches") }
    func runThreadGitAction(thread: GoatThreadRef, input: ThreadGitActionRequest) async throws -> ThreadGitActionOutcome { throw unattached("runThreadGitAction") }
    func pullThreadGitBranch(thread: GoatThreadRef) async throws -> ThreadGitActionOutcome { throw unattached("pullThreadGitBranch") }
    func createThreadGitBranch(thread: GoatThreadRef, branchName: String) async throws -> ThreadGitStatusSnapshot { throw unattached("createThreadGitBranch") }
    func checkoutThreadGitBranch(thread: GoatThreadRef, branchName: String) async throws -> ThreadGitStatusSnapshot { throw unattached("checkoutThreadGitBranch") }
    func createThreadGitWorktree(thread: GoatThreadRef, input: ThreadGitCreateWorktreeInput) async throws -> ThreadGitStatusSnapshot { throw unattached("createThreadGitWorktree") }
    func linkThreadPullRequest(thread: GoatThreadRef, reference: String) async throws -> ThreadGitStatusSnapshot { throw unattached("linkThreadPullRequest") }
    func unlinkThreadPullRequest(thread: GoatThreadRef, url: String) async throws -> ThreadGitStatusSnapshot { throw unattached("unlinkThreadPullRequest") }
    func setThreadPullRequestWatch(thread: GoatThreadRef, url: String, watching: Bool) async throws -> ThreadGitStatusSnapshot { throw unattached("setThreadPullRequestWatch") }
}

actor RemovalGate {
    private var startedContinuation: CheckedContinuation<Void, Never>?
    private var releaseContinuation: CheckedContinuation<Void, Never>?
    private var started = false
    private var released = false

    func arriveAndWait() async {
        started = true
        startedContinuation?.resume()
        startedContinuation = nil
        if released { return }
        await withCheckedContinuation { continuation in
            if released { continuation.resume() } else { releaseContinuation = continuation }
        }
    }

    func waitUntilStarted() async {
        if started { return }
        await withCheckedContinuation { continuation in
            if started { continuation.resume() } else { startedContinuation = continuation }
        }
    }

    func release() {
        released = true
        releaseContinuation?.resume()
        releaseContinuation = nil
    }
}

@MainActor
@Suite("Settings project overview model")
struct SettingsProjectOverviewModelTests {
    private func sampleSnapshot(
        miniConnected: Bool = true,
        olderSettled: [String: SettingsProjectOlderSettledState]? = [
            "studio": SettingsProjectOlderSettledState(
                environmentID: "studio", beforeMs: 1_000, countsByProjectID: ["p1": 2], sideChatCountsByProjectID: ["p1": 0]
            ),
            "mini": SettingsProjectOlderSettledState(
                environmentID: "mini", beforeMs: 1_000, countsByProjectID: [:], sideChatCountsByProjectID: [:]
            ),
        ]
    ) -> SettingsProjectOverviewSnapshot {
        let defaultScript = SettingsProjectActionScript(id: "d1", name: "Setup", command: "pnpm i", runOnWorktreeCreate: true)
        let studio = SettingsProjectOverviewEnvironment(
            id: "studio", label: "Mac Studio", displayURL: "studio.local",
            isConnected: true, canOperate: true, canReadFilesystem: true, canWriteSettings: true,
            supportsProjectOrganization: true, supportsProjectSettingsOverrides: true,
            defaultProjectScripts: [defaultScript], projectSettingsFolded: true
        )
        let mini = SettingsProjectOverviewEnvironment(
            id: "mini", label: "Mac mini", displayURL: "mini.local",
            isConnected: miniConnected, canOperate: true, canReadFilesystem: true, canWriteSettings: true,
            supportsProjectOrganization: true, supportsProjectSettingsOverrides: true,
            defaultProjectScripts: [], projectSettingsFolded: true
        )
        let m1 = SettingsProjectOverviewMember(
            projectID: "p1", environmentID: "studio", title: "goat", workspaceRoot: "/studio/goat",
            repositoryCanonicalKey: "repo:goat", repositoryDisplayName: "goat-si/goat", repositoryName: "goat"
        )
        let m2 = SettingsProjectOverviewMember(
            projectID: "p2", environmentID: "mini", title: "goat", workspaceRoot: "/mini/goat",
            repositoryCanonicalKey: "repo:goat", repositoryDisplayName: "goat-si/goat", repositoryName: "goat"
        )
        let mOther = SettingsProjectOverviewMember(
            projectID: "p3", environmentID: "studio", title: "notes", workspaceRoot: "/studio/notes"
        )
        let g1 = SettingsProjectOverviewGroup(
            key: "repo:goat", label: "goat-si/goat", representative: m1, members: [m1, m2], pinned: false, archived: false
        )
        let g2 = SettingsProjectOverviewGroup(
            key: "local:notes", label: "notes", representative: mOther, members: [mOther], pinned: false, archived: true
        )
        let threads = [
            SettingsProjectOverviewThread(environmentID: "studio", projectID: "p1", isSubagent: false, isSideChat: false, settledAtMs: nil),
            SettingsProjectOverviewThread(environmentID: "studio", projectID: "p1", isSubagent: true, isSideChat: false, settledAtMs: nil),
            SettingsProjectOverviewThread(environmentID: "mini", projectID: "p2", isSubagent: false, isSideChat: false, settledAtMs: nil),
        ]
        return SettingsProjectOverviewSnapshot(
            environments: [studio, mini],
            groups: [g1, g2],
            threads: threads,
            olderSettledByEnvironment: olderSettled
        )
    }

    @Test func filtersSelectedMembersByConnectedSelectedEnvironmentsAndRenamesOnlySelected() async {
        let client = StubProjectOverviewClient(snapshot: sampleSnapshot())
        let scope = SettingsScopeStore()
        scope.selection.selectProject("repo:goat")
        let model = SettingsProjectOverviewModel(client: client, scopeStore: scope)
        await model.refresh()

        #expect(model.selectedMembers.map(\.projectID) == ["p1", "p2"])
        #expect(!model.hasOtherMembers)
        #expect(model.selectableProjectGroups.map(\.key) == ["repo:goat", "local:notes"])

        // Filter to Mac Studio only -> only p1 is selected; hasOtherMembers becomes true.
        scope.selection.toggleEnvironment("mini", connected: ["studio", "mini"], known: ["studio", "mini"])
        model.syncScopeIdentity()
        #expect(model.selectedMembers.map(\.projectID) == ["p1"])
        #expect(model.hasOtherMembers)

        // Rename updates ONLY selected member p1.
        model.draftName = "GOAT Studio"
        #expect(model.canSaveName)
        await model.saveName()
        #expect(client.updateCalls.map(\.project) == ["p1"])
        #expect(client.updateCalls.first?.update.title == "GOAT Studio")
        #expect(model.draftName == nil)
    }

    @Test func organizeUpdatesAllMembersSequentiallyStoppingOnFirstFailureAndRespectsOffline() async {
        let offlineClient = StubProjectOverviewClient(snapshot: sampleSnapshot(miniConnected: false))
        let offlineScope = SettingsScopeStore()
        offlineScope.selection.selectProject("repo:goat")
        let offlineModel = SettingsProjectOverviewModel(client: offlineClient, scopeStore: offlineScope)
        await offlineModel.refresh()
        #expect(offlineModel.canOrganize)
        #expect(offlineModel.isOrganizeOffline)

        let client = StubProjectOverviewClient(snapshot: sampleSnapshot(miniConnected: true))
        client.failUpdateProjectID = "p1"
        let scope = SettingsScopeStore()
        scope.selection.selectProject("repo:goat")
        scope.selection.toggleEnvironment("mini", connected: ["studio", "mini"], known: ["studio", "mini"])
        let model = SettingsProjectOverviewModel(client: client, scopeStore: scope)
        await model.refresh()

        // Even though mini is filtered out, organize targets allMembers sequentially and stops at p1 failure.
        await model.setPinned(true)
        #expect(client.updateCalls.map(\.project) == ["p1"])
        #expect(model.alert?.title == "Failed to update \"goat\"")
        #expect(model.alert?.message == "Update rejected")

        client.failUpdateProjectID = nil
        model.dismissAlert()
        await model.setArchived(true)
        #expect(client.updateCalls.suffix(2).map(\.project) == ["p1", "p2"])
    }

    @Test func removalConfirmUsesRealLoadedPlusUnloadedCountOrUnknownAndGuardsReentrancy() async {
        let client = StubProjectOverviewClient(snapshot: sampleSnapshot())
        let scope = SettingsScopeStore()
        scope.selection.selectProject("repo:goat")
        let model = SettingsProjectOverviewModel(client: client, scopeStore: scope)
        await model.refresh()

        // 2 loaded top-level threads (p1 + p2, excluding p1 subagent) + 2 unloaded older settled on studio = 4 threads.
        model.requestRemovalForSelectedMembers()
        #expect(model.removalPending)
        #expect(model.removalConfirmation?.title == "Remove project")
        #expect(model.removalConfirmation?.confirmText == "Remove project")
        #expect(model.removalConfirmation?.message == [
            "Remove project \"goat-si/goat\" and delete its 4 threads?",
            "This removes 2 grouped project entries.",
            "Those threads and any archived threads are deleted from GOAT. Provider sessions are kept.",
            "This removes only the project entries, not the files on disk.",
            "This action cannot be undone.",
        ].joined(separator: "\n"))

        // Second request while pending is ignored.
        let firstConfirm = model.removalConfirmation
        model.requestCheckoutRemoval(model.selectedMembers[0])
        #expect(model.removalConfirmation == firstConfirm)
        model.cancelRemoval()
        #expect(!model.removalPending)
        #expect(model.removalConfirmation == nil)

        // P15C-08: without older-settled metadata, removal confirm asks "... and delete its threads?" (unknown).
        let unknownClient = StubProjectOverviewClient(snapshot: sampleSnapshot(olderSettled: nil))
        let unknownScope = SettingsScopeStore()
        unknownScope.selection.selectProject("repo:goat")
        let unknownModel = SettingsProjectOverviewModel(client: unknownClient, scopeStore: unknownScope)
        await unknownModel.refresh()
        unknownModel.requestRemovalForSelectedMembers()
        #expect(unknownModel.removalConfirmation?.message.hasPrefix("Remove project \"goat-si/goat\" and delete its threads?") == true)
    }

    @Test func finishProjectRemovalRespectsFocusedPageClosedPageAndMovedFilter() async {
        // Case 1: Filter stayed on removed project and page is focused -> leaves page and clears filter.
        do {
            let client = StubProjectOverviewClient(snapshot: sampleSnapshot())
            client.failDraftClear = true // Best-effort draft clearing must not fail removal.
            let scope = SettingsScopeStore()
            scope.selection.selectProject("repo:goat")
            var leftCount = 0
            let model = SettingsProjectOverviewModel(client: client, scopeStore: scope, onLeavePage: { leftCount += 1 })
            model.setPageFocused(true)
            await model.refresh()
            model.requestRemovalForSelectedMembers()
            await model.confirmRemoval()
            #expect(leftCount == 1)
            #expect(scope.selection.selectedProjectKey == nil)
            #expect(client.deleteCalls.map(\.project) == ["p1", "p2"])
            #expect(client.deleteCalls.allSatisfy { $0.force })
            #expect(client.clearedDraftCalls.map(\.project) == ["p1", "p2"])
        }

        // Case 2: Page closes while removal is in flight -> does NOT leave again, DOES clear filter.
        do {
            let gate = RemovalGate()
            let client = StubProjectOverviewClient(snapshot: sampleSnapshot())
            client.onDeleteStart = { _, projectID in
                if projectID == "p1" { await gate.arriveAndWait() }
            }
            let scope = SettingsScopeStore()
            scope.selection.selectProject("repo:goat")
            var leftCount = 0
            let model = SettingsProjectOverviewModel(client: client, scopeStore: scope, onLeavePage: { leftCount += 1 })
            model.setPageFocused(true)
            await model.refresh()
            model.requestRemovalForSelectedMembers()
            let task = Task { await model.confirmRemoval() }
            await gate.waitUntilStarted()
            #expect(model.isRemoving)
            model.setPageFocused(false)
            await gate.release()
            await task.value
            #expect(leftCount == 0)
            #expect(scope.selection.selectedProjectKey == nil)
            #expect(!model.isRemoving)
        }

        // Case 3: Filter moves to another project while removal is in flight -> neither leaves nor clears the new selection.
        do {
            let gate = RemovalGate()
            let client = StubProjectOverviewClient(snapshot: sampleSnapshot())
            client.onDeleteStart = { _, projectID in
                if projectID == "p1" { await gate.arriveAndWait() }
            }
            let scope = SettingsScopeStore()
            scope.selection.selectProject("repo:goat")
            var leftCount = 0
            let model = SettingsProjectOverviewModel(client: client, scopeStore: scope, onLeavePage: { leftCount += 1 })
            model.setPageFocused(true)
            await model.refresh()
            model.requestRemovalForSelectedMembers()
            let task = Task { await model.confirmRemoval() }
            await gate.waitUntilStarted()
            scope.selection.selectProject("local:notes")
            await gate.release()
            await task.value
            #expect(leftCount == 0)
            #expect(scope.selection.selectedProjectKey == "local:notes")
        }

        // Case 4: Removing one checkout of a multi-member group stays on page and keeps selection.
        do {
            let client = StubProjectOverviewClient(snapshot: sampleSnapshot())
            let scope = SettingsScopeStore()
            scope.selection.selectProject("repo:goat")
            var leftCount = 0
            let model = SettingsProjectOverviewModel(client: client, scopeStore: scope, onLeavePage: { leftCount += 1 })
            model.setPageFocused(true)
            await model.refresh()
            model.requestCheckoutRemoval(model.selectedMembers[0])
            #expect(model.removalConfirmation?.title == "Remove checkout")
            await model.confirmRemoval()
            #expect(leftCount == 0)
            #expect(scope.selection.selectedProjectKey == "repo:goat")
        }
    }

    @Test func actionsSectionLoadsRepoFileAndSupportsTurnOffInheritAndRefusals() async {
        let client = StubProjectOverviewClient(snapshot: sampleSnapshot())
        let repoSetup = SettingsProjectActionScript(id: "setup", name: "Install", command: "pnpm install", runOnWorktreeCreate: true)
        client.actionsFiles["mini:/mini/goat"] = SettingsProjectFileResult(status: .valid, relativePath: "goat.json", setupScript: repoSetup)
        let scope = SettingsScopeStore()
        scope.selection.selectProject("repo:goat")
        let model = SettingsProjectOverviewModel(client: client, scopeStore: scope)
        await model.refresh()

        let studioMember = model.selectedMembers[0]
        let miniMember = model.selectedMembers[1]
        let studioActions = model.actionsPresentation(for: studioMember)
        #expect(studioActions?.sourceLabel == "Inherited from environment defaults")
        #expect(studioActions?.canTurnOff == true)
        #expect(studioActions?.optedOut == false)

        let miniActions = model.actionsPresentation(for: miniMember)
        #expect(miniActions?.sourceLabel == "Repository setup from goat.json")
        #expect(miniActions?.effectiveScripts.map(\.command) == ["pnpm install"])
        #expect(miniActions?.canTurnOff == true)

        await model.updateActions(for: studioMember, change: .turnOff)
        #expect(client.actionsUpdateCalls.last?.change == .turnOff)
        let optedOut = model.actionsPresentation(for: model.selectedMembers[0])
        #expect(optedOut?.optedOut == true)

        await model.updateActions(for: model.selectedMembers[0], change: .inherit)
        #expect(client.actionsUpdateCalls.last?.change == .inherit)
        #expect(model.actionsPresentation(for: model.selectedMembers[0])?.optedOut == false)
    }

    @Test func projectOverviewCallersNeverRelyOnDefaultUnloadedThreadCount() throws {
        let root = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appendingPathComponent("Sources/Features/SettingsSuite/ProjectOverview", isDirectory: true)
        let files = try FileManager.default.contentsOfDirectory(at: root, includingPropertiesForKeys: nil)
            .filter { $0.pathExtension == "swift" }
        #expect(!files.isEmpty)
        for file in files {
            let content = try String(contentsOf: file, encoding: .utf8)
            #expect(!content.contains("unloadedThreadCount: ProjectUnloadedThreadCount ="),
                    "\(file.lastPathComponent) must not default unloadedThreadCount (P15C-08)")
            if content.contains("planProjectRemoval(") {
                #expect(content.contains("unloadedThreadCount:"),
                        "\(file.lastPathComponent) must pass explicit unloadedThreadCount to planProjectRemoval (P15C-08)")
            }
        }
    }
}
