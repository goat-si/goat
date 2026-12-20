import Foundation
import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class WaveArchIOSMig04Tests: XCTestCase {
    // MARK: - RustPrStoreBridge & PullRequestCoordinatorStore Integration

    func testPrStoreBridgeUpsertFilterChecksRollupAndWatch() {
        let store = RustPrStoreBridge()
        let entryA = PullRequestListEntry(
            environmentId: "env-1",
            projectId: "proj-1",
            repository: "goat-si/goat",
            number: 6888,
            title: "Wave 2 Rust FFI handles",
            url: "https://github.com/goat-si/goat/pull/6888",
            state: .open,
            isDraft: false,
            mergeability: .mergeable,
            author: PullRequestActor(login: "jun"),
            headBranch: "feat/rust-wave2",
            baseBranch: "goat2",
            headSha: "sha-aaa",
            labels: [PullRequestLabelItem(name: "rust")],
            checksState: .pending,
            updatedAtMs: 2_000
        )
        let entryB = PullRequestListEntry(
            environmentId: "env-1",
            projectId: "proj-1",
            repository: "goat-si/pen",
            number: 42,
            title: "Draft transport tweak",
            url: "https://github.com/goat-si/pen/pull/42",
            state: .draft,
            isDraft: true,
            mergeability: .behind,
            author: PullRequestActor(login: "alice"),
            headBranch: "fix/pen",
            baseBranch: "main",
            headSha: "sha-bbb",
            checksState: .passing,
            updatedAtMs: 1_000
        )

        store.syncEntries([entryA, entryB], replacingAll: true)
        XCTAssertEqual(store.trackedCount, 2)

        // Filter by state & query through RustPrStoreBridge
        let openResults = store.filterEntries(
            [entryA, entryB],
            controls: PullRequestListControls(state: .open),
            query: "#6888",
            environmentId: "env-1"
        )
        XCTAssertEqual(openResults.map(\.number), [6888])

        // Check rollup computation and head-SHA staleness enforcement
        let rollup = store.upsertChecks(
            prID: entryA.id,
            expectedHeadSha: "sha-aaa",
            checks: [
                PrCheckRunItem(checkID: "c1", name: "build", status: .completed, conclusion: .success),
                PrCheckRunItem(checkID: "c2", name: "lint", status: .completed, conclusion: .failure),
            ]
        )
        XCTAssertEqual(rollup, .failing)

        // Mismatched head SHA must be rejected (nil) rather than silently clobbering rollup
        let staleRollup = store.upsertChecks(
            prID: entryA.id,
            expectedHeadSha: "sha-stale",
            checks: [
                PrCheckRunItem(checkID: "c1", name: "build", status: .completed, conclusion: .success),
            ]
        )
        XCTAssertNil(staleRollup)

        // Watch toggle tracked in store
        XCTAssertTrue(store.setWatched(prID: entryA.id, watched: true))
        XCTAssertEqual(store.watchedCount, 1)

        // Replacing sync prunes removed PRs
        store.syncEntries([entryA], replacingAll: true)
        XCTAssertEqual(store.trackedCount, 1)
    }

    func testPullRequestDetailRefreshLiveChecksUpdatesRollupViaPrStore() async {
        let target = GoatPullRequestTarget(
            environmentId: "env-1",
            projectId: "proj-1",
            repository: "goat-si/goat",
            number: 7001
        )
        let entry = PullRequestListEntry(
            environmentId: "env-1",
            projectId: "proj-1",
            repository: "goat-si/goat",
            number: 7001,
            title: "Check rollup sync",
            url: "https://github.com/goat-si/goat/pull/7001",
            state: .open,
            headBranch: "feat/checks",
            baseBranch: "goat2",
            headSha: "sha-live-1",
            checksState: .pending
        )
        let detail = PullRequestDetailRecord(
            entry: entry,
            body: "Body",
            checks: [PrCheckRunItem(checkID: "c1", name: "ci", status: .inProgress, conclusion: .pending)]
        )
        let spy = ChecksSpyClient(
            checks: [
                PrCheckRunItem(checkID: "c1", name: "ci", status: .completed, conclusion: .success),
                PrCheckRunItem(checkID: "c2", name: "tests", status: .completed, conclusion: .success),
            ]
        )
        let prefs = PullRequestPreferencesStore(
            storage: MemoryPullRequestStorage(),
            settingsPreferences: SettingsPreferences(storage: MemoryPreferenceStorage())
        )
        let coordinator = PullRequestCoordinatorStore(client: spy, preferences: prefs)
        let vm = PullRequestDetailViewModel(target: target, coordinator: coordinator, detail: detail)

        await vm.refreshLiveChecks()
        XCTAssertEqual(vm.detail?.entry.checksState, .passing)
        XCTAssertEqual(vm.detail?.checks.count, 2)
    }

    // MARK: - RustDiffReadStoreBridge & ThreadReviewSelectionStore Integration

    func testDiffReadStoreBridgeParsesUnifiedDiffAndTracksReviewedState() {
        let bridge = RustDiffReadStoreBridge()
        let patch = """
        diff --git a/Sources/A.swift b/Sources/A.swift
        --- a/Sources/A.swift
        +++ b/Sources/A.swift
        @@ -1,2 +1,3 @@ func hello()
         let a = 1
        -let b = 2
        +let b = 3
        +let c = 4
        \\ No newline at end of file
        diff --git a/Assets/icon.png b/Assets/icon.png
        Binary files a/Assets/icon.png and b/Assets/icon.png differ
        """

        let files = bridge.loadUnifiedDiff(scope: .workingTree, rawDiff: patch)
        XCTAssertEqual(files.count, 2)
        XCTAssertEqual(files[0].summary.path, "Sources/A.swift")
        XCTAssertEqual(files[0].summary.additions, 2)
        XCTAssertEqual(files[0].summary.deletions, 1)
        XCTAssertEqual(files[0].hunks.first?.heading, "func hello()")
        XCTAssertTrue(files[1].summary.isBinary)

        XCTAssertFalse(bridge.isReviewed(scope: .workingTree, path: "Sources/A.swift"))
        XCTAssertTrue(bridge.toggleReviewed(scope: .workingTree, path: "Sources/A.swift"))
        XCTAssertTrue(bridge.isReviewed(scope: .workingTree, path: "Sources/A.swift"))
        XCTAssertFalse(bridge.toggleReviewed(scope: .workingTree, path: "Sources/A.swift"))
        XCTAssertFalse(bridge.isReviewed(scope: .workingTree, path: "Sources/A.swift"))

        // Shared PR unified diff decoder uses the same bridge
        let prFiles = LiveGoatCoreClient.parseUnifiedDiffPatch(patch)
        XCTAssertEqual(prFiles.map(\.summary.path), ["Sources/A.swift", "Assets/icon.png"])
        XCTAssertEqual(prFiles[0].summary.additions, 2)
        XCTAssertEqual(prFiles[0].summary.deletions, 1)
    }

    func testThreadReviewSelectionStoreSyncsReviewedFlagWithDiffReadStore() {
        let store = ThreadReviewSelectionStore()
        let thread = GoatThreadRef(environmentId: "env-1", threadId: "thr-1")
        let patch = """
        diff --git a/Sources/Foo.swift b/Sources/Foo.swift
        --- a/Sources/Foo.swift
        +++ b/Sources/Foo.swift
        @@ -1,1 +1,2 @@
         let x = 1
        +let y = 2
        """
        store.syncDiff(patch, thread: thread, sectionID: "working-tree")
        let fileID = "working-tree:f0:Sources/Foo.swift"
        XCTAssertFalse(store.isFileViewed(fileID, thread: thread, sectionID: "working-tree"))
        store.toggleFileViewed(fileID, thread: thread, sectionID: "working-tree")
        XCTAssertTrue(store.isFileViewed(fileID, thread: thread, sectionID: "working-tree"))
        XCTAssertTrue(store.isFileCollapsed(fileID, thread: thread, sectionID: "working-tree"))
        store.reset()
        XCTAssertFalse(store.isFileViewed(fileID, thread: thread, sectionID: "working-tree"))
    }

    // MARK: - RustGitWriteStoreBridge & Git ViewModels Integration

    func testGitWriteStoreBridgeValidatesBranchPathsCommitDraftAndConfirmation() throws {
        let bridge = RustGitWriteStoreBridge(environmentID: "env-1", repoPath: "/work/goat")
        let snapshot = ThreadGitStatusSnapshot(
            isRepo: true,
            refName: "main",
            isDefaultRef: true,
            hasPrimaryRemote: true,
            hasUpstream: true,
            hasWorkingTreeChanges: true,
            workingTreeFiles: [
                ThreadGitWorkingTreeFile(path: "Sources/App.swift", insertions: 5, deletions: 2),
                ThreadGitWorkingTreeFile(path: "Sources/Other.swift", insertions: 1, deletions: 0),
            ],
            aheadCount: 0,
            behindCount: 0,
            worktreePath: "/work/goat"
        )
        bridge.applySnapshot(status: snapshot, branches: [
            ThreadGitBranchEntry(name: "main", current: true, isDefault: true, isRemote: false),
            ThreadGitBranchEntry(name: "feat/existing", current: false, isDefault: false, isRemote: false),
        ])

        // Repo-relative path validation rejects traversal and absolute paths
        XCTAssertThrowsError(try bridge.validateStagePaths(["../escape.swift"]))
        XCTAssertThrowsError(try bridge.validateStagePaths(["/etc/passwd"]))
        XCTAssertNoThrow(try bridge.validateStagePaths(["Sources/App.swift"]))

        // Branch validation rejects invalid git refs and existing branch duplicates
        XCTAssertThrowsError(try bridge.validateCreateBranch(name: "bad..branch", baseRef: nil, checkout: true))
        XCTAssertThrowsError(try bridge.validateCreateBranch(name: "feat/existing", baseRef: nil, checkout: true))
        let createSpec = try bridge.validateCreateBranch(name: "feat/mig04", baseRef: "main", checkout: true)
        XCTAssertEqual(createSpec.method, "git.branch.create")

        // Commit draft validation
        XCTAssertThrowsError(try bridge.validateCommitDraft(subject: "   ", body: "", amend: false))
        let commitSpec = try bridge.validateCommitDraft(subject: "feat: wire GitWriteStoreHandle", body: "", amend: false)
        XCTAssertEqual(commitSpec.method, "git.commit")

        // Single-use confirmation challenge for destructive actions
        let challenge = try bridge.requestConfirmation(action: .discardChanges, targets: ["Sources/App.swift"], nowMs: 10_000)
        XCTAssertFalse(challenge.token.isEmpty)
        let discardSpec = try bridge.buildDiscardRequest(
            paths: ["Sources/App.swift"],
            confirmationToken: challenge.token,
            nowMs: 10_500
        )
        XCTAssertEqual(discardSpec.method, "git.discard")
        // Reusing a consumed single-use token must fail
        XCTAssertThrowsError(try bridge.buildDiscardRequest(
            paths: ["Sources/App.swift"],
            confirmationToken: challenge.token,
            nowMs: 10_600
        ))
    }

    func testGitBranchesViewModelRejectsInvalidWorktreePathViaRustBridge() async {
        let thread = GoatThreadRef(environmentId: "env-1", threadId: "thr-git")
        let status = ThreadGitStatusSnapshot(
            isRepo: true,
            refName: "main",
            isDefaultRef: true,
            worktreePath: "/work/goat",
            capabilities: ThreadGitCapabilities(
                canWriteSourceControl: true,
                canChangeThreadBranch: true,
                canManageBranchRefs: true,
                canCreateWorktree: true
            )
        )
        let feedback = ThreadGitActionFeedbackStore()
        let vm = GitBranchesViewModel(
            thread: thread,
            client: PreviewGoatCoreClient(),
            feedbackStore: feedback,
            initialStatus: status
        )
        vm.worktreeBaseBranch = "main"
        vm.worktreeBranchName = "bad..ref"
        let created = await vm.createWorktree()
        XCTAssertFalse(created)
        XCTAssertNotNil(feedback.failure(for: thread))
    }

    // MARK: - C-Gate R1 Regression Tests

    func testLegacyPersistedReviewDraftsDecodeWithoutDataLoss() throws {
        let target = GoatPullRequestTarget(
            environmentId: "env-1", projectId: "proj-1", repository: "goat-si/goat", number: 6888, host: "github.com"
        )
        let legacyJSON = """
        {
          "\(target.storageKey)": {
            "summary": "Legacy summary",
            "comment": "Inline reply",
            "replacingDraftID": null,
            "comments": [
              {
                "id": "c-add",
                "path": "Sources/A.swift",
                "oldPath": null,
                "positionKind": "added",
                "oldLine": null,
                "newLine": 12,
                "side": "right",
                "headSHA": "sha-1",
                "code": "let x = 1",
                "body": "Looks good"
              },
              {
                "id": "c-del",
                "path": "Sources/B.swift",
                "oldPath": "Sources/OldB.swift",
                "positionKind": "deleted",
                "oldLine": 4,
                "newLine": null,
                "side": "left",
                "headSHA": "sha-1",
                "code": "let y = 2",
                "body": "Why removed?"
              },
              {
                "id": "c-ctx",
                "path": "Sources/C.swift",
                "oldPath": null,
                "positionKind": "context",
                "oldLine": 8,
                "newLine": 9,
                "side": "left",
                "headSHA": "sha-1",
                "code": "return ok",
                "body": "Check edge case"
              }
            ]
          }
        }
        """
        let storage = MemoryPullRequestStorage(store: ["goat.pr.reviewDrafts": Data(legacyJSON.utf8)])
        let prefs = PullRequestPreferencesStore(
            storage: storage,
            settingsPreferences: SettingsPreferences(storage: MemoryPreferenceStorage())
        )
        let coordinator = PullRequestCoordinatorStore(client: PreviewGoatCoreClient(), preferences: prefs)
        let restored = coordinator.draft(for: target)
        XCTAssertEqual(restored.summary, "Legacy summary")
        XCTAssertEqual(restored.comment, "Inline reply")
        XCTAssertEqual(restored.comments.count, 3)
        guard restored.comments.count == 3 else { return }
        XCTAssertEqual(restored.comments[0].position, .added(newLine: 12))
        XCTAssertEqual(restored.comments[1].position, .deleted(oldLine: 4))
        XCTAssertEqual(restored.comments[2].position, .context(oldLine: 8, newLine: 9, side: .left))
    }

    func testThreadReviewSelectionStoreReconcilesPreViewedClearAndIndexShift() {
        let store = ThreadReviewSelectionStore()
        let thread = GoatThreadRef(environmentId: "env-1", threadId: "thr-sync")
        let sectionID = "working-tree"
        let patchOne = """
        diff --git a/Sources/B.swift b/Sources/B.swift
        --- a/Sources/B.swift
        +++ b/Sources/B.swift
        @@ -1,1 +1,2 @@
         let b = 1
        +let b2 = 2
        """
        let patchTwo = """
        diff --git a/Sources/A.swift b/Sources/A.swift
        --- a/Sources/A.swift
        +++ a/Sources/A.swift
        @@ -1,1 +1,2 @@
         let a = 1
        +let a2 = 2
        diff --git a/Sources/B.swift b/Sources/B.swift
        --- a/Sources/B.swift
        +++ a/Sources/B.swift
        @@ -1,1 +1,2 @@
         let b = 1
        +let b2 = 2
        """

        // 1. Toggle viewed before syncDiff, then syncDiff, then toggle again -> must unview cleanly
        store.toggleFileViewed("\(sectionID):f0:Sources/B.swift", thread: thread, sectionID: sectionID)
        store.syncDiff(patchOne, thread: thread, sectionID: sectionID)
        XCTAssertTrue(store.isFileViewed("\(sectionID):f0:Sources/B.swift", thread: thread, sectionID: sectionID))
        store.toggleFileViewed("\(sectionID):f0:Sources/B.swift", thread: thread, sectionID: sectionID)
        XCTAssertFalse(store.isFileViewed("\(sectionID):f0:Sources/B.swift", thread: thread, sectionID: sectionID))

        // 2. Index shift: view at f0, reload where B shifts to f1, unview at f1, reload back to f0 -> stays unviewed
        store.toggleFileViewed("\(sectionID):f0:Sources/B.swift", thread: thread, sectionID: sectionID)
        store.syncDiff(patchTwo, thread: thread, sectionID: sectionID)
        XCTAssertTrue(store.isFileViewed("\(sectionID):f1:Sources/B.swift", thread: thread, sectionID: sectionID))
        store.toggleFileViewed("\(sectionID):f1:Sources/B.swift", thread: thread, sectionID: sectionID)
        store.syncDiff(patchOne, thread: thread, sectionID: sectionID)
        XCTAssertFalse(store.isFileViewed("\(sectionID):f0:Sources/B.swift", thread: thread, sectionID: sectionID))

        // 3. Clearing diff clears viewed state
        store.toggleFileViewed("\(sectionID):f0:Sources/B.swift", thread: thread, sectionID: sectionID)
        XCTAssertTrue(store.isFileViewed("\(sectionID):f0:Sources/B.swift", thread: thread, sectionID: sectionID))
        store.syncDiff(nil, thread: thread, sectionID: sectionID)
        XCTAssertFalse(store.isFileViewed("\(sectionID):f0:Sources/B.swift", thread: thread, sectionID: sectionID))
    }

    func testPrStoreBridgeHandlesUnicodeQueryClosedDraftAndWhitespaceSha() {
        let store = RustPrStoreBridge()
        let closedDraft = PullRequestListEntry(
            environmentId: "env-1", projectId: "proj-1", repository: "goat-si/goat", number: 9100,
            title: "CAFÉ layout draft", url: "https://github.com/goat-si/goat/pull/9100",
            state: .closed, isDraft: true, headBranch: "feat/cafe", baseBranch: "goat2",
            headSha: "sha-9100", updatedAtMs: 5_000
        )
        store.syncEntries([closedDraft], replacingAll: true)

        let controls = PullRequestListControls(state: .all, filters: PullRequestListSubfilters(draft: .only))
        let matched = store.filterEntries([closedDraft], controls: controls, query: "café", environmentId: "env-1")
        XCTAssertEqual(matched.map(\.number), [9100])
        XCTAssertNil(store.upsertChecks(prID: closedDraft.id, expectedHeadSha: "   ", checks: []))
    }

    func testGitCommitAllowsBracketRoutePathsAndWorktreeAllowsBlankWorktreePath() async {
        let thread = GoatThreadRef(environmentId: "env-1", threadId: "thr-brackets")
        let status = ThreadGitStatusSnapshot(
            isRepo: true,
            refName: "feat/routes",
            isDefaultRef: false,
            hasWorkingTreeChanges: true,
            workingTreeFiles: [
                ThreadGitWorkingTreeFile(path: "app/users/[id]/page.tsx", insertions: 10, deletions: 2),
            ],
            worktreePath: "   ",
            capabilities: ThreadGitCapabilities(
                canWriteSourceControl: true,
                canChangeThreadBranch: true,
                canManageBranchRefs: true,
                canCreateWorktree: true,
                gitTextGenerationAvailable: true
            )
        )
        let feedback = ThreadGitActionFeedbackStore()
        let commitVM = GitCommitViewModel(
            thread: thread,
            client: PreviewGoatCoreClient(),
            feedbackStore: feedback,
            initialStatus: status
        )
        commitVM.commitMessage = "feat: add dynamic user route"
        let committed = await commitVM.submitCommit(featureBranch: false)
        XCTAssertTrue(committed)

        let branchesVM = GitBranchesViewModel(
            thread: thread,
            client: PreviewGoatCoreClient(),
            feedbackStore: feedback,
            initialStatus: status
        )
        branchesVM.worktreeBaseBranch = "main"
        branchesVM.worktreeBranchName = "feat/clean-wt"
        let created = await branchesVM.createWorktree()
        XCTAssertTrue(created)
    }
}

private final class ChecksSpyClient: GoatCoreClientForwarding, @unchecked Sendable {
    private let base = PreviewGoatCoreClient()
    private let stubbedChecks: [PrCheckRunItem]
    init(checks: [PrCheckRunItem]) {
        self.stubbedChecks = checks
    }
    var readyForwardingTarget: (any GoatCoreClientProtocol)? { base }
    func forwardingTarget(operation: String) async throws -> any GoatCoreClientProtocol { base }
    func loadPullRequestChecks(target: GoatPullRequestTarget) async throws -> [PrCheckRunItem] {
        stubbedChecks
    }
}
