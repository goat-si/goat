import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class S8cNewTaskPickerBranchListTests: XCTestCase {
    private let directory = FileManager.default.temporaryDirectory
        .appendingPathComponent("s8c-branch-files-\(UUID().uuidString)", isDirectory: true)

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: directory)
    }

    private func makeFlow(
        _ client: any GoatCoreClientProtocol = PreviewGoatCoreClient()
    ) -> NewTaskFlowStore {
        let store = NewTaskDraftStore(
            fileURL: directory.appendingPathComponent("drafts.json"),
            scheduler: { _, work in work() }
        )
        return NewTaskFlowStore(client: client, store: store)
    }

    private func activateGoatDraft(
        in flow: NewTaskFlowStore,
        mode: NewTaskWorkspaceMode = .local
    ) -> String {
        let draftId = flow.activate(
            GoatThreadDraft(
                requestId: "req-branch",
                environmentId: "mac-studio",
                projectId: "proj-goat"
            )
        )
        flow.store.update(draftId) { record in
            record.workspace.mode = mode
        }
        return draftId
    }

    // MARK: - Paging

    func testInitialLoadAndNextCursorPagingAppendsAndStopsAtEnd() async {
        let client = PreviewGoatCoreClient()
        let cwd = "/Users/jun/Developer/goat"
        client.setNewTaskBranchPageSize(2)
        client.setNewTaskBranches([
            NewTaskBranchRef(name: "main", current: true, isDefault: true),
            NewTaskBranchRef(name: "goat2"),
            NewTaskBranchRef(name: "feature/a"),
            NewTaskBranchRef(name: "feature/b"),
            NewTaskBranchRef(name: "feature/c"),
        ], cwd: cwd)

        let flow = makeFlow(client)
        await flow.loadContext()
        _ = activateGoatDraft(in: flow, mode: .local)

        let model = NewTaskBranchListModel(flow: flow, debounceScheduler: { _, work in work() })
        await model.loadInitial()

        XCTAssertEqual(model.branches.map(\.name), ["main", "goat2"])
        XCTAssertEqual(model.nextCursor, 2)
        XCTAssertTrue(model.hasMore)
        XCTAssertNil(model.emptyState)

        await model.loadNextPage()
        XCTAssertEqual(model.branches.map(\.name), ["main", "goat2", "feature/a", "feature/b"])
        XCTAssertEqual(model.nextCursor, 4)
        XCTAssertTrue(model.hasMore)

        await model.loadNextPage()
        XCTAssertEqual(model.branches.map(\.name), ["main", "goat2", "feature/a", "feature/b", "feature/c"])
        XCTAssertNil(model.nextCursor)
        XCTAssertFalse(model.hasMore)

        let readsAfterEnd = client.newTaskBranchReads.count
        await model.loadNextPage()
        XCTAssertEqual(client.newTaskBranchReads.count, readsAfterEnd, "loadNextPage is a no-op once nextCursor is nil")

        await model.refresh()
        XCTAssertEqual(model.branches.map(\.name), ["main", "goat2"])
        XCTAssertEqual(client.newTaskBranchReads.last, "\(cwd)||local|-|true")

        // Page 2 error keeps page 1 visible and allows retrying page 2 cleanly.
        client.forcedError = .rpcFailure(message: "Temporary timeout")
        await model.loadNextPage()
        XCTAssertEqual(model.branches.map(\.name), ["main", "goat2"])
        XCTAssertEqual(model.errorMessage, "Temporary timeout")
        XCTAssertEqual(model.nextCursor, 2)

        client.forcedError = nil
        await model.loadNextPage()
        XCTAssertNil(model.errorMessage)
        XCTAssertEqual(model.branches.map(\.name), ["main", "goat2", "feature/a", "feature/b"])
    }

    // MARK: - Search Debounce Coalescing

    func testSearchDebounceCoalescesRapidEditsToSingleSanitizedRead() async {
        let client = PreviewGoatCoreClient()
        let cwd = "/Users/jun/Developer/goat"
        client.setNewTaskBranches([
            NewTaskBranchRef(name: "main", current: true, isDefault: true),
            NewTaskBranchRef(name: "feature/ios-01"),
            NewTaskBranchRef(name: "feature/ios-02"),
            NewTaskBranchRef(name: "fix/android-01"),
        ], cwd: cwd)

        let flow = makeFlow(client)
        await flow.loadContext()
        _ = activateGoatDraft(in: flow, mode: .local)

        var scheduled: [(TimeInterval, @MainActor () -> Void)] = []
        let model = NewTaskBranchListModel(
            flow: flow,
            debounceScheduler: { delay, work in scheduled.append((delay, work)) }
        )
        await model.loadInitial()
        XCTAssertEqual(client.newTaskBranchReads.count, 1)

        model.updateQuery("feature")
        model.updateQuery("feature/ios")
        model.updateQuery("  feature/ios 02  ")

        XCTAssertEqual(scheduled.count, 3)
        XCTAssertEqual(scheduled.map(\.0), [0.15, 0.15, 0.15])
        XCTAssertTrue(model.isDebouncingQuery)
        XCTAssertEqual(model.sanitizedQuery, "feature/ios-02")
        XCTAssertEqual(client.newTaskBranchReads.count, 1, "no host search fires before the debounce window completes")
        XCTAssertEqual(model.visibleBranches.map(\.name), ["feature/ios-02"], "local filter updates immediately")

        // Flush every queued callback; stale generations must be ignored so only the last query runs.
        for (_, work) in scheduled {
            work()
        }
        await model.waitForCurrentLoad()

        XCTAssertFalse(model.isDebouncingQuery)
        XCTAssertEqual(model.debouncedQuery, "feature/ios-02")
        XCTAssertEqual(client.newTaskBranchReads.count, 2, "rapid edits coalesce into a single host request")
        XCTAssertEqual(client.newTaskBranchReads.last, "\(cwd)|feature/ios-02|local|-|false")
        XCTAssertEqual(model.visibleBranches.map(\.name), ["feature/ios-02"])
    }

    // MARK: - RefKind, Title, and Badges per Workspace Mode

    func testRefKindTitleAndBadgesFollowWorkspaceMode() async {
        let client = PreviewGoatCoreClient()
        let cwd = "/Users/jun/Developer/goat"
        let localMain = NewTaskBranchRef(name: "main", current: true, isDefault: true)
        let worktreeBranch = NewTaskBranchRef(name: "goat2", worktreePath: "/Users/jun/.goat2/worktrees/goat2/goat2")
        let remoteBranch = NewTaskBranchRef(name: "origin/release/1.2", isRemote: true, remoteName: "origin")
        let defaultOnly = NewTaskBranchRef(name: "develop", isDefault: true)
        let plain = NewTaskBranchRef(name: "topic/clean")
        client.setNewTaskBranches([localMain, worktreeBranch, remoteBranch, defaultOnly, plain], cwd: cwd)

        let flow = makeFlow(client)
        await flow.loadContext()
        let draftId = activateGoatDraft(in: flow, mode: .local)

        let model = NewTaskBranchListModel(flow: flow, debounceScheduler: { _, work in work() })
        XCTAssertEqual(model.navigationTitle, "Branch")
        XCTAssertEqual(model.refKind, .local)
        XCTAssertFalse(model.showsStartFromRemote)

        await model.loadInitial()
        XCTAssertEqual(client.newTaskBranchReads.last, "\(cwd)||local|-|false")
        XCTAssertFalse(model.branches.contains(where: \.isRemote))

        XCTAssertEqual(model.badge(for: localMain), "CURRENT")
        XCTAssertEqual(model.badge(for: worktreeBranch), "WORKTREE")
        XCTAssertEqual(model.badge(for: remoteBranch), "REMOTE")
        XCTAssertEqual(model.badge(for: defaultOnly), "DEFAULT")
        XCTAssertNil(model.badge(for: plain))

        flow.store.update(draftId) { $0.workspace.mode = .worktree }
        XCTAssertEqual(model.navigationTitle, "Base branch")
        XCTAssertEqual(model.refKind, .all)
        XCTAssertTrue(model.showsStartFromRemote)

        await model.loadInitial()
        XCTAssertEqual(client.newTaskBranchReads.last, "\(cwd)||all|-|false")
        XCTAssertTrue(model.branches.contains(where: { $0.name == "origin/release/1.2" && $0.isRemote }))
    }

    // MARK: - Start From Remote

    func testStartFromRemoteTogglesStartFromOriginInDraftWorkspace() async {
        let client = PreviewGoatCoreClient()
        let flow = makeFlow(client)
        await flow.loadContext()
        let draftId = activateGoatDraft(in: flow, mode: .worktree)

        let model = NewTaskBranchListModel(flow: flow, debounceScheduler: { _, work in work() })
        XCTAssertFalse(model.startFromOrigin)
        XCTAssertEqual(flow.store.record(draftId)?.workspace.startFromOrigin, false)

        model.setStartFromOrigin(true)
        XCTAssertTrue(model.startFromOrigin)
        XCTAssertEqual(flow.store.record(draftId)?.workspace.startFromOrigin, true)

        model.setStartFromOrigin(false)
        XCTAssertFalse(model.startFromOrigin)
        XCTAssertEqual(flow.store.record(draftId)?.workspace.startFromOrigin, false)
    }

    // MARK: - Empty, Loading, and Error + Retry States

    func testEmptyLoadingNoMatchesAndErrorRetryMessages() async {
        let client = PreviewGoatCoreClient()
        let cwd = "/Users/jun/Developer/goat"
        client.setNewTaskBranches([NewTaskBranchRef(name: "main", current: true)], cwd: cwd)

        let flow = makeFlow(client)
        await flow.loadContext()
        _ = activateGoatDraft(in: flow, mode: .local)

        var scheduled: [@MainActor () -> Void] = []
        let model = NewTaskBranchListModel(
            flow: flow,
            debounceScheduler: { _, work in scheduled.append(work) }
        )

        XCTAssertEqual(model.emptyState, .loading)
        XCTAssertEqual(model.emptyState?.message, "Loading branches…")

        client.forcedError = .rpcFailure(message: "Host offline")
        await model.loadInitial()
        XCTAssertEqual(model.emptyState, .error("Host offline"))
        XCTAssertEqual(model.emptyState?.message, "Host offline")
        XCTAssertEqual(model.emptyState?.showsRetryButton, true)

        client.forcedError = nil
        await model.retry()
        XCTAssertNil(model.emptyState)
        XCTAssertEqual(model.branches.map(\.name), ["main"])
        XCTAssertEqual(client.newTaskBranchReads.last, "\(cwd)||local|-|true")

        model.updateQuery("missing-branch")
        XCTAssertEqual(model.emptyState, .loading, "while debouncing with no local matches, stays in loading state")
        for work in scheduled { work() }
        scheduled.removeAll()
        await model.waitForCurrentLoad()
        XCTAssertEqual(model.emptyState, .noMatches)
        XCTAssertEqual(model.emptyState?.message, "No matching branches")
        XCTAssertEqual(model.emptyState?.showsRetryButton, false)

        client.setNewTaskBranches([], cwd: cwd)
        model.updateQuery("")
        for work in scheduled { work() }
        scheduled.removeAll()
        await model.waitForCurrentLoad()
        XCTAssertEqual(model.emptyState, .empty)
        XCTAssertEqual(model.emptyState?.message, "No branches available")
    }

    // MARK: - Selection and Checkout-in-Progress State

    func testSelectionSavesBranchInWorktreeAndLocalModes() async {
        let client = PreviewGoatCoreClient()
        let cwd = "/Users/jun/Developer/goat"
        let main = NewTaskBranchRef(name: "main", current: true, isDefault: true)
        let feature = NewTaskBranchRef(name: "feature/ios-05")
        let remote = NewTaskBranchRef(name: "origin/release/1.2", isRemote: true, remoteName: "origin")
        client.setNewTaskBranches([main, feature, remote], cwd: cwd)

        let flow = makeFlow(client)
        await flow.loadContext()
        let draftId = activateGoatDraft(in: flow, mode: .worktree)
        let model = NewTaskBranchListModel(flow: flow, debounceScheduler: { _, work in work() })
        await model.loadInitial()

        let worktreeSaved = await model.selectBranch(remote)
        XCTAssertTrue(worktreeSaved)
        XCTAssertTrue(client.switchedNewTaskBranches.isEmpty)
        XCTAssertEqual(flow.store.record(draftId)?.workspace.branch?.name, "origin/release/1.2")
        XCTAssertEqual(model.selectedBranchName, "origin/release/1.2")
        XCTAssertTrue(model.isSelected(remote))

        flow.store.update(draftId) {
            $0.workspace.mode = .local
            $0.workspace.branch = nil
        }
        let localSaved = await model.selectBranch(feature)
        XCTAssertTrue(localSaved)
        XCTAssertEqual(client.switchedNewTaskBranches, ["feature/ios-05"])
        XCTAssertEqual(flow.store.record(draftId)?.workspace.branch?.name, "feature/ios-05")
        XCTAssertEqual(flow.store.record(draftId)?.workspace.branch?.current, true)
    }

    func testCheckoutInProgressStateGuardsConcurrentTapsAndSurfacesErrors() async {
        let backing = PreviewGoatCoreClient()
        let cwd = "/Users/jun/Developer/goat"
        let main = NewTaskBranchRef(name: "main", current: true, isDefault: true)
        let next = NewTaskBranchRef(name: "feature/next")
        let other = NewTaskBranchRef(name: "feature/other")
        backing.setNewTaskBranches([main, next, other], cwd: cwd)

        let pausable = PausableBranchSwitchClient(backing: backing)
        let flow = makeFlow(pausable)
        await flow.loadContext()
        let draftId = activateGoatDraft(in: flow, mode: .local)
        let model = NewTaskBranchListModel(flow: flow, debounceScheduler: { _, work in work() })
        await model.loadInitial()

        let firstSelection = Task { await model.selectBranch(next) }
        await pausable.waitUntilSwitching()

        XCTAssertTrue(model.isCheckingOut)
        XCTAssertTrue(flow.isCheckingOut(draftId))
        XCTAssertEqual(model.checkingOutBranchName, "feature/next")

        let concurrentAttempt = await model.selectBranch(other)
        XCTAssertFalse(concurrentAttempt, "concurrent selection is refused while checkout is in flight")

        pausable.resumeFailure(GoatCoreError.rpcFailure(message: "Dirty working tree"))
        let firstOutcome = await firstSelection.value
        XCTAssertFalse(firstOutcome)
        XCTAssertFalse(model.isCheckingOut)
        XCTAssertNil(model.checkingOutBranchName)
        XCTAssertEqual(flow.checkoutErrors[draftId], "Dirty working tree")

        let retrySelection = Task { await model.selectBranch(next) }
        await pausable.waitUntilSwitching()
        pausable.resumeSuccess()
        let retryOutcome = await retrySelection.value
        XCTAssertTrue(retryOutcome)
        XCTAssertFalse(model.isCheckingOut)
        XCTAssertNil(flow.checkoutErrors[draftId])
        XCTAssertEqual(flow.store.record(draftId)?.workspace.branch?.name, "feature/next")
    }

    // MARK: - Files Context & Attachments

    func testFilesContextBuiltFromActiveDraftAndNilWithoutProject() async {
        let client = PreviewGoatCoreClient()
        let flow = makeFlow(client)
        await flow.loadContext()

        XCTAssertNil(NewTaskFilesRouteSupport.filesContext(for: flow), "no active draft yields nil context")

        let draftId = activateGoatDraft(in: flow, mode: .local)
        let context = NewTaskFilesRouteSupport.filesContext(for: flow)
        XCTAssertEqual(
            context,
            GoatFilesContext(
                environmentId: "mac-studio",
                projectId: "proj-goat",
                cwd: "/Users/jun/Developer/goat",
                projectName: "goat"
            )
        )

        flow.store.update(draftId) { $0.workspace.worktreePath = " /workspace/branch " }
        XCTAssertEqual(NewTaskFilesRouteSupport.filesContext(for: flow)?.cwd, "/workspace/branch")

        flow.store.update(draftId) { $0.projectId = nil }
        XCTAssertNil(NewTaskFilesRouteSupport.filesContext(for: flow), "draft without a project yields nil context")

        XCTAssertEqual(NewTaskFilesUnavailableCopy.filesTitle, "Files unavailable")
        XCTAssertEqual(NewTaskFilesUnavailableCopy.noWorkspaceDetail, "This thread does not have an active workspace path.")
        XCTAssertEqual(NewTaskFilesUnavailableCopy.fileTitle, "File unavailable")
        XCTAssertEqual(NewTaskFilesUnavailableCopy.invalidPathDetail, "This file path is invalid.")
    }

    func testAttachmentPreviewResolvesImageTextGenericFileAndMissing() async throws {
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let imageURL = directory.appendingPathComponent("shot.png")
        let textURL = directory.appendingPathComponent("notes.txt")
        let pdfURL = directory.appendingPathComponent("spec.pdf")
        try Data([0x89, 0x50, 0x4E, 0x47]).write(to: imageURL)
        try Data("hello attachment".utf8).write(to: textURL)
        try Data("%PDF-1.4".utf8).write(to: pdfURL)

        let flow = makeFlow()
        await flow.loadContext()
        let draftId = activateGoatDraft(in: flow, mode: .local)
        flow.store.update(draftId) { record in
            record.attachments = [
                ComposerDraftRecord.Attachment(
                    ComposerAttachmentItem(
                        id: "att-img",
                        fileName: "shot.png",
                        mimeType: "image/png",
                        sizeLabel: "12 KB",
                        localURI: imageURL.absoluteString
                    )
                ),
                ComposerDraftRecord.Attachment(
                    ComposerAttachmentItem(
                        id: "att-txt",
                        fileName: "notes.txt",
                        mimeType: "text/plain",
                        sizeLabel: "16 B",
                        localURI: textURL.absoluteString
                    )
                ),
                ComposerDraftRecord.Attachment(
                    ComposerAttachmentItem(
                        id: "att-pdf",
                        fileName: "spec.pdf",
                        mimeType: "application/pdf",
                        sizeLabel: "1.2 MB",
                        localURI: pdfURL.absoluteString
                    )
                ),
            ]
        }

        let imgPreview = NewTaskFilesRouteSupport.attachmentPreview(for: flow, attachmentId: "att-img")
        guard case .image(let resolvedImageURL, let imageName, let imageSubtitle) = imgPreview else {
            return XCTFail("expected image preview, got \(imgPreview)")
        }
        XCTAssertEqual(imageName, "shot.png")
        XCTAssertEqual(imageSubtitle, "Draft attachment · 12 KB")
        XCTAssertTrue(FileManager.default.fileExists(atPath: resolvedImageURL.path))

        let txtPreview = NewTaskFilesRouteSupport.attachmentPreview(for: flow, attachmentId: "att-txt")
        guard case .text(_, let textName, let textSubtitle, let contents, let truncated) = txtPreview else {
            return XCTFail("expected text preview, got \(txtPreview)")
        }
        XCTAssertEqual(textName, "notes.txt")
        XCTAssertEqual(textSubtitle, "Draft attachment · 16 B")
        XCTAssertEqual(contents, "hello attachment")
        XCTAssertFalse(truncated)

        let pdfPreview = NewTaskFilesRouteSupport.attachmentPreview(for: flow, attachmentId: "att-pdf")
        XCTAssertEqual(
            pdfPreview,
            .file(fileName: "spec.pdf", mimeType: "application/pdf", subtitle: "Draft attachment · 1.2 MB", fileExists: true)
        )

        XCTAssertEqual(
            NewTaskFilesRouteSupport.attachmentPreview(for: flow, attachmentId: "missing"),
            .missing
        )
    }

    func testPublicScreenInitializersCompile() async {
        let client = PreviewGoatCoreClient()
        let flow = makeFlow(client)
        await flow.loadContext()
        _ = activateGoatDraft(in: flow, mode: .local)

        let branchScreen = NewTaskBranchScreen(flow: flow, onBack: {})
        let filesScreen = NewTaskFilesScreen(flow: flow, client: client, onOpenFile: { _ in })
        let fileScreen = NewTaskFileScreen(flow: flow, client: client, path: "README.md")
        let attachmentScreen = NewTaskAttachmentScreen(flow: flow, attachmentId: "att-1")

        _ = (branchScreen, filesScreen, fileScreen, attachmentScreen)
    }
}

private final class PausableBranchSwitchClient: GoatCoreClientProtocol, @unchecked Sendable {
    private let backing: PreviewGoatCoreClient
    private let lock = NSLock()
    private var pendingSwitch: (environmentId: String, cwd: String, refName: String)?
    private var continuation: CheckedContinuation<String?, any Error>?
    private var waiters: [CheckedContinuation<Void, Never>] = []
    private var isSwitching = false

    init(backing: PreviewGoatCoreClient) { self.backing = backing }

    func waitUntilSwitching() async {
        await withCheckedContinuation { cont in
            let ready = lock.withLock { () -> Bool in
                if isSwitching { return true }
                waiters.append(cont)
                return false
            }
            if ready { cont.resume() }
        }
    }

    func resumeSuccess() {
        let (call, cont) = lock.withLock { () -> ((String, String, String)?, CheckedContinuation<String?, any Error>?) in
            defer { pendingSwitch = nil; continuation = nil; isSwitching = false }
            return (pendingSwitch, continuation)
        }
        guard let call, let cont else { return }
        Task {
            do {
                let result = try await backing.switchNewTaskBranch(environmentId: call.0, cwd: call.1, refName: call.2)
                cont.resume(returning: result)
            } catch {
                cont.resume(throwing: error)
            }
        }
    }

    func resumeFailure(_ error: any Error) {
        let cont = lock.withLock { () -> CheckedContinuation<String?, any Error>? in
            defer { pendingSwitch = nil; continuation = nil; isSwitching = false }
            return continuation
        }
        cont?.resume(throwing: error)
    }

    func loadNewTaskContext() async throws -> NewTaskContextSnapshot { try await backing.loadNewTaskContext() }
    func openScratchLocation(environmentId: String) async throws -> NewTaskStartLocation { try await backing.openScratchLocation(environmentId: environmentId) }
    func loadNewTaskBranches(environmentId: String, cwd: String, query: String, refKind: NewTaskRefKind, cursor: Int?, refresh: Bool) async throws -> NewTaskBranchPage {
        try await backing.loadNewTaskBranches(environmentId: environmentId, cwd: cwd, query: query, refKind: refKind, cursor: cursor, refresh: refresh)
    }
    func switchNewTaskBranch(environmentId: String, cwd: String, refName: String) async throws -> String? {
        try await withCheckedThrowingContinuation { cont in
            let readyWaiters = lock.withLock { () -> [CheckedContinuation<Void, Never>] in
                pendingSwitch = (environmentId, cwd, refName)
                continuation = cont
                isSwitching = true
                defer { waiters.removeAll() }
                return waiters
            }
            for waiter in readyWaiters { waiter.resume() }
        }
    }
    func enqueueNewThread(_ request: NewTaskEnqueueRequest) async throws -> GoatThreadRef { try await backing.enqueueNewThread(request) }
    func newThreadEnqueueStatus(messageId: String) async throws -> GoatThreadRef? { try await backing.newThreadEnqueueStatus(messageId: messageId) }
    var projectsManagerClient: (any ProjectsManagerClient)? { backing.projectsManagerClient }

    private func unimplemented(_ name: String) -> GoatCoreError { .coreBindingNotAttached(operation: name) }
    func loadWorkspaceSnapshot() async throws -> WorkspaceSnapshot { throw unimplemented(#function) }
    func selectMachine(id: String) async throws -> WorkspaceSnapshot { throw unimplemented(#function) }
    func reconnectMachine(id: String) async throws -> MachineSummary { throw unimplemented(#function) }
    func removeMachine(id: String) async throws -> WorkspaceSnapshot { throw unimplemented(#function) }
    func pairMachine(input: PairingMethodInput) async throws -> MachineSummary { throw unimplemented(#function) }
    func launchBotPrompt(botID: String, prompt: String, modelID: String?) async throws -> ThreadSummary { throw unimplemented(#function) }
    func searchThreads(query: ThreadSearchQuery) async throws -> ThreadPageResult { throw unimplemented(#function) }
    func setThreadPinned(threadID: String, isPinned: Bool) async throws -> ThreadSummary { throw unimplemented(#function) }
    func setThreadArchived(threadID: String, isArchived: Bool) async throws -> ThreadSummary { throw unimplemented(#function) }
    func resolveDecision(decisionID: String, action: InboxDecisionAction) async throws { throw unimplemented(#function) }
    func answerDecision(decisionID: String, answer: String) async throws { throw unimplemented(#function) }
    func loadThreadDetail(threadID: String, machineID: String?) async throws -> ThreadDetailSnapshot { throw unimplemented(#function) }
    func sendMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem], configuration: ComposerConfiguration?) async throws -> ThreadMessageItem { throw unimplemented(#function) }
    func stopThreadRun(threadID: String) async throws -> ThreadDetailSnapshot { throw unimplemented(#function) }
    func updateComposerConfiguration(threadID: String, configuration: ComposerConfiguration) async throws -> ComposerConfiguration { throw unimplemented(#function) }
    func queueOutboxMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem]) async throws -> OutboxMessageEntry { throw unimplemented(#function) }
    func retryOutboxMessage(entryID: String) async throws -> ThreadMessageItem { throw unimplemented(#function) }
    func cancelOutboxMessage(entryID: String) async throws { throw unimplemented(#function) }
    func loadLibrarySettings(identity: GoatAppIdentity) async throws -> LibrarySettingsSnapshot { throw unimplemented(#function) }
    func updateNotificationPrivacy(_ mode: NotificationPrivacyMode) async throws -> NotificationPrivacyMode { throw unimplemented(#function) }
    func updateAppearancePreference(_ preference: AppearancePreference) async throws -> AppearancePreference { throw unimplemented(#function) }
    func clearVolatileCache() async throws -> StorageCacheBreakdown { throw unimplemented(#function) }
    func loadDiffSnapshot(threadID: String?, scope: DiffScope) async throws -> DiffSnapshot { throw unimplemented(#function) }
    func loadDiffFile(threadID: String?, scope: DiffScope, path: String) async throws -> DiffFileDetail { throw unimplemented(#function) }
    func toggleDiffFileReviewed(threadID: String?, scope: DiffScope, path: String) async throws -> Bool { throw unimplemented(#function) }
    func loadDiffReviewComments(threadID: String?, path: String) async throws -> [PrReviewCommentItem] { throw unimplemented(#function) }
    func loadFilesSnapshot(threadID: String?, dirPath: String) async throws -> FilesSnapshot { throw unimplemented(#function) }
    func setDirectoryExpanded(threadID: String?, dirPath: String, expanded: Bool) async throws -> FilesSnapshot { throw unimplemented(#function) }
    func loadFilePreview(threadID: String?, path: String, startLine: Int, endLine: Int) async throws -> FilePreviewResult { throw unimplemented(#function) }
    func searchFiles(threadID: String?, query: String, limit: Int) async throws -> [FileSearchMatchItem] { throw unimplemented(#function) }
    func invalidateFilePath(threadID: String?, path: String) async throws -> FilesSnapshot { throw unimplemented(#function) }
    func loadTerminalSnapshot(threadID: String?) async throws -> TerminalSnapshot { throw unimplemented(#function) }
    func selectTerminalSession(sessionID: String) async throws -> TerminalSnapshot { throw unimplemented(#function) }
    func createTerminalSession(threadID: String?, cwd: String?, title: String?) async throws -> TerminalSessionItem { throw unimplemented(#function) }
    func sendTerminalInput(sessionID: String, input: String) async throws -> TerminalSessionItem { throw unimplemented(#function) }
    func clearTerminalScrollback(sessionID: String) async throws -> TerminalSessionItem { throw unimplemented(#function) }
    func reconnectTerminalSession(sessionID: String) async throws -> TerminalSessionItem { throw unimplemented(#function) }
    func closeTerminalSession(sessionID: String) async throws -> TerminalSnapshot { throw unimplemented(#function) }
    func loadPullRequests(filter: PrFilter) async throws -> PrSnapshot { throw unimplemented(#function) }
    func loadPullRequestDetail(prID: String) async throws -> PrDetailItem { throw unimplemented(#function) }
    func setPullRequestWatched(prID: String, watched: Bool) async throws -> PrSummaryItem { throw unimplemented(#function) }
    func performPullRequestAction(prID: String, action: PrActionKind) async throws -> PrDetailItem { throw unimplemented(#function) }
}
