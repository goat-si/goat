import XCTest
@testable import GoatMobileiOSCore

/// P14C-11: Unsent row project icon/favicon fallback, machine symbol, trailing divider, and default-branch fallback
/// (`thread-list-v2-items.tsx:176-274, 345-347`, `threadListV2ListItems.ts:396-404`,
/// `use-pending-draft-branch.ts:10-34`, `new-task-context-presentation.ts:125-185`).
@MainActor
final class S8ThreadsPendingRowChromeTests: XCTestCase {
    private let directory = FileManager.default.temporaryDirectory
        .appendingPathComponent("s8-pending-chrome-\(UUID().uuidString)")

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: directory)
    }

    private var fileURL: URL { directory.appendingPathComponent("drafts.json") }

    private func makeStore() -> NewTaskDraftStore {
        NewTaskDraftStore(fileURL: fileURL, scheduler: { _, work in work() })
    }

    /// Project icon renders RN's `ProjectFavicon` fallback (`folder.fill`) whenever the project or title is present,
    /// and hides when neither exists.
    func testProjectIconFollowsProjectPresence() {
        let draft = NewTaskPendingDraft(
            draftId: "d1", environmentId: "mac-studio", projectId: "proj-goat",
            title: "Build row chrome", branch: "main", updatedAt: Date(timeIntervalSince1970: 100)
        )
        let withProject = ThreadPendingDraftRowPresentation.resolve(
            draft: draft, hasProject: true, projectTitle: "goat", machineLabel: nil, machineKind: nil
        )
        XCTAssertEqual(withProject.projectIconSymbol, "folder.fill")

        let withTitleOnly = ThreadPendingDraftRowPresentation.resolve(
            draft: draft, hasProject: false, projectTitle: "goat", machineLabel: nil, machineKind: nil
        )
        XCTAssertEqual(withTitleOnly.projectIconSymbol, "folder.fill")

        let withoutProject = ThreadPendingDraftRowPresentation.resolve(
            draft: draft, hasProject: false, projectTitle: nil, machineLabel: nil, machineKind: nil
        )
        XCTAssertNil(withoutProject.projectIconSymbol)
    }

    /// Machine symbol uses `NewTaskEnvironmentPickerModel.symbolName(for:)` only when both machineLabel (multi-machine)
    /// and machineKind are present (`thread-list-v2-items.tsx:263-272`).
    func testMachineSymbolAppearsOnlyWithMultiMachineLabelAndMatchesExistingMapping() {
        let draft = NewTaskPendingDraft(
            draftId: "d1", environmentId: "macbookpro2", projectId: "proj-goat",
            title: "Check machine icon", branch: "main", updatedAt: Date(timeIntervalSince1970: 100)
        )
        let laptop = ThreadPendingDraftRowPresentation.resolve(
            draft: draft, hasProject: true, projectTitle: "goat",
            machineLabel: "macbookpro2", machineKind: .laptop
        )
        XCTAssertEqual(laptop.machineSymbol, NewTaskEnvironmentPickerModel.symbolName(for: .laptop))

        let server = ThreadPendingDraftRowPresentation.resolve(
            draft: draft, hasProject: true, projectTitle: "goat",
            machineLabel: "cc-linux-01", machineKind: .server
        )
        XCTAssertEqual(server.machineSymbol, NewTaskEnvironmentPickerModel.symbolName(for: .server))

        let singleMachine = ThreadPendingDraftRowPresentation.resolve(
            draft: draft, hasProject: true, projectTitle: "goat",
            machineLabel: nil, machineKind: .laptop
        )
        XCTAssertNil(singleMachine.machineSymbol, "RN hides the machine symbol when only one environment is saved")
    }

    /// Trailing divider matches RN `threadListV2ListItems.ts:396-404`: shown between consecutive pending rows and
    /// between the last pending row and an active thread row; hidden before a shelf header or at the end of the list.
    func testTrailingDividerFollowsRNRule() {
        let thread = ThreadListRowModel(
            thread: ThreadSummary(
                id: "t1", title: "Active", projectName: "goat", machineName: "mac-studio",
                previewText: "", runState: .idle, unreadCount: 0, isPinned: false, machineID: "mac-studio"
            ),
            lifecycle: ThreadListLifecycle(), variant: .card, snoozed: false, pinned: false,
            canMoveUp: false, canMoveDown: false
        )
        XCTAssertTrue(ThreadsTabView.pendingTrailingDivider(at: 0, count: 2, nextItem: nil))
        XCTAssertTrue(ThreadsTabView.pendingTrailingDivider(at: 1, count: 2, nextItem: .row(thread)))
        XCTAssertFalse(ThreadsTabView.pendingTrailingDivider(at: 1, count: 2, nextItem: .shelfHeader(.settled, count: 2, expanded: false)))
        XCTAssertFalse(ThreadsTabView.pendingTrailingDivider(at: 1, count: 2, nextItem: nil))

        let draft = NewTaskPendingDraft(
            draftId: "d1", environmentId: "mac-studio", projectId: "proj-goat",
            title: "Divider check", branch: "main", updatedAt: Date(timeIntervalSince1970: 100)
        )
        let presentation = ThreadPendingDraftRowPresentation.resolve(
            draft: draft, hasProject: true, projectTitle: "goat", machineLabel: nil, showTrailingDivider: true
        )
        XCTAssertTrue(presentation.showTrailingDivider)
    }

    /// Default-branch fallback derives the branch for drafts without a stored branch without mutating the draft store,
    /// matching `use-pending-draft-branch.ts:10-34` and `new-task-context-presentation.ts:125-185`.
    func testDefaultBranchFallbackResolvesForDraftsAndLoadsRefs() async throws {
        let refs = [
            NewTaskBranchRef(name: "feature/wip", current: true, isDefault: false),
            NewTaskBranchRef(name: "main", current: false, isDefault: true),
            NewTaskBranchRef(name: "origin/main", isRemote: true, remoteName: "origin", isDefault: true),
        ]
        XCTAssertEqual(
            NewTaskPendingDrafts.resolveFallbackBranch(mode: .worktree, isGitRepository: true, isScratch: false, branches: refs),
            "main",
            "worktree mode falls back to the default branch"
        )
        XCTAssertEqual(
            NewTaskPendingDrafts.resolveFallbackBranch(mode: .local, isGitRepository: true, isScratch: false, branches: refs),
            "feature/wip",
            "local mode falls back to the current checkout branch first"
        )
        XCTAssertNil(
            NewTaskPendingDrafts.resolveFallbackBranch(mode: .worktree, isGitRepository: false, isScratch: false, branches: refs)
        )
        XCTAssertNil(
            NewTaskPendingDrafts.resolveFallbackBranch(mode: .worktree, isGitRepository: true, isScratch: true, branches: refs)
        )

        let store = makeStore()
        store.update("d-no-branch") {
            $0.environmentId = "mac-studio"
            $0.projectId = "proj-goat"
            $0.text = "Draft waiting on default branch"
            $0.workspace = NewTaskWorkspaceSelection(mode: .worktree, branch: nil)
        }
        let client = PreviewGoatCoreClient()
        let project = NewTaskProjectOption(
            id: "proj-goat", environmentId: "mac-studio", title: "goat",
            workspaceRoot: "/Users/jun/Developer/goat", isGitRepository: true
        )
        let list = NewTaskPendingDraftList(
            store: store,
            client: client,
            projectTitle: { _, _ in "goat" },
            project: { _, _ in project },
            open: { _ in }
        )
        await list.loadMissingBranches()

        let draft = try XCTUnwrap(list.drafts.first)
        XCTAssertEqual(list.resolvedBranch(for: draft), "main")
        XCTAssertNil(store.record("d-no-branch")?.workspace.branch, "fallback branch is derived and never written back to the store")

        let rowPresentation = ThreadPendingDraftRowPresentation.resolve(
            draft: draft, hasProject: true, projectTitle: "goat",
            fallbackBranch: list.resolvedBranch(for: draft), machineLabel: nil
        )
        XCTAssertEqual(rowPresentation.branch, "main")
    }
}
