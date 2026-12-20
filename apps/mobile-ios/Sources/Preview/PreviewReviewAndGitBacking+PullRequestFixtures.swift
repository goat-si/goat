import Foundation

extension PreviewReviewAndGitBacking {
    static let pushRejectedDemoThreadID = "thr-pen-route"
    static let pushRejectedDemoMessage =
        "Push rejected (non-fast-forward): origin/feat/tailscale-route-probe has new commits. Pull latest before pushing."

    func seedPullRequestDemoThreads() {
        statusByThread["thr-keychain"] = Self.sampleOpenPRGitStatus()
        branchesByThread["thr-keychain"] = Self.sampleBranches()
        reviewSectionsByThread["thr-keychain"] = Self.sampleReviewSections()

        statusByThread["thr-ci-nightly"] = Self.sampleDraftStackedPRGitStatus()
        branchesByThread["thr-ci-nightly"] = Self.sampleBranches()
        reviewSectionsByThread["thr-ci-nightly"] = Self.sampleReviewSections()

        statusByThread[Self.pushRejectedDemoThreadID] = Self.samplePushRejectedGitStatus()
        branchesByThread[Self.pushRejectedDemoThreadID] = Self.sampleBranches()
        reviewSectionsByThread[Self.pushRejectedDemoThreadID] = Self.sampleReviewSections()
    }

    /// Returns a live-equivalent `GoatCoreError.rpcFailure` on the designated demo thread so simulator
    /// walks can exercise the uniform `"Git action failed"` toast and banner without demo-only error types.
    func demoActionFailure(for threadID: String, action: ThreadGitStackedAction) -> GoatCoreError? {
        guard threadID == Self.pushRejectedDemoThreadID else { return nil }
        switch action {
        case .push, .commitPush, .commitPushPR, .createPR:
            return .rpcFailure(message: Self.pushRejectedDemoMessage)
        case .commit:
            return nil
        }
    }

    /// Preserves project identity, repository, and linked pull requests across preview Git mutations.
    func updatingStatus(
        _ current: ThreadGitStatusSnapshot,
        refName: String?,
        isDefaultRef: Bool,
        hasUpstream: Bool,
        hasWorkingTreeChanges: Bool? = nil,
        workingTreeFiles: [ThreadGitWorkingTreeFile],
        aheadCount: Int,
        behindCount: Int,
        aheadOfDefaultCount: Int?,
        pr: ThreadGitPullRequestInfo?,
        worktreePath: String? = nil,
        projectId: String? = nil,
        repository: String? = nil,
        linkedPullRequests: [ThreadGitLinkedPullRequest]? = nil
    ) -> ThreadGitStatusSnapshot {
        ThreadGitStatusSnapshot(
            isRepo: current.isRepo,
            refName: refName,
            isDefaultRef: isDefaultRef,
            hasPrimaryRemote: current.hasPrimaryRemote,
            hasUpstream: hasUpstream,
            hasWorkingTreeChanges: hasWorkingTreeChanges ?? !workingTreeFiles.isEmpty,
            workingTreeFiles: workingTreeFiles,
            aheadCount: aheadCount,
            behindCount: behindCount,
            aheadOfDefaultCount: aheadOfDefaultCount,
            pr: pr,
            sourceControlProviderKind: current.sourceControlProviderKind,
            worktreePath: worktreePath ?? current.worktreePath,
            projectId: projectId ?? current.projectId,
            repository: repository ?? current.repository,
            linkedPullRequests: linkedPullRequests ?? current.linkedPullRequests,
            capabilities: current.capabilities
        )
    }

    /// Mirrors live `git_run_action` (`crates/goat2-host-forge/src/forge/host/git_ops.rs:95`) linking a
    /// newly created PR to the thread with live-shape fields only.
    func linkingCreatedPullRequest(
        _ pr: ThreadGitPullRequestInfo,
        additions: Int,
        deletions: Int,
        to existing: [ThreadGitLinkedPullRequest]
    ) -> [ThreadGitLinkedPullRequest] {
        guard let number = pr.number, let url = pr.url else { return existing }
        let repo = pr.repository ?? "goat-si/goat"
        if existing.contains(where: { $0.url == url }) {
            return existing
        }
        let link = ThreadGitLinkedPullRequest(
            repository: repo,
            number: number,
            url: url,
            title: pr.title,
            state: pr.state ?? "open",
            isDraft: false,
            checksState: nil,
            additions: additions,
            deletions: deletions,
            isWatching: false,
            hasConflicts: false,
            source: "branch",
            stackSize: nil,
            depth: 0,
            projectId: pr.projectId
        )
        return [link] + existing
    }

    static func sampleOpenPRGitStatus() -> ThreadGitStatusSnapshot {
        ThreadGitStatusSnapshot(
            isRepo: true,
            refName: "goat2_nt_ios_s12_pull_requests",
            isDefaultRef: false,
            hasPrimaryRemote: true,
            hasUpstream: true,
            hasWorkingTreeChanges: false,
            workingTreeFiles: [],
            aheadCount: 0,
            behindCount: 0,
            aheadOfDefaultCount: 3,
            pr: ThreadGitPullRequestInfo(
                number: 6528,
                state: "open",
                url: "https://github.com/goat-si/goat/pull/6528",
                title: "feat(mobile-ios): Pull request routes, inline review and guide",
                repository: "goat-si/goat",
                projectId: PreviewGoatCoreFixtures.goatProjectID
            ),
            sourceControlProviderKind: .github,
            worktreePath: "/Users/dev/goat/worktrees/goat2-nt-ios-s12",
            projectId: PreviewGoatCoreFixtures.goatProjectID,
            repository: "goat-si/goat",
            linkedPullRequests: [
                ThreadGitLinkedPullRequest(
                    repository: "goat-si/goat",
                    number: 6528,
                    url: "https://github.com/goat-si/goat/pull/6528",
                    title: "feat(mobile-ios): Pull request routes, inline review and guide",
                    state: "open",
                    isDraft: false,
                    checksState: "passing",
                    additions: 1_240,
                    deletions: 186,
                    isWatching: true,
                    hasConflicts: false,
                    source: "branch",
                    stackSize: 3,
                    depth: 0,
                    projectId: PreviewGoatCoreFixtures.goatProjectID
                ),
            ],
            capabilities: ThreadGitCapabilities()
        )
    }

    static func sampleDraftStackedPRGitStatus() -> ThreadGitStatusSnapshot {
        ThreadGitStatusSnapshot(
            isRepo: true,
            refName: "feat/cellular-backoff",
            isDefaultRef: false,
            hasPrimaryRemote: true,
            hasUpstream: true,
            hasWorkingTreeChanges: true,
            workingTreeFiles: [
                ThreadGitWorkingTreeFile(path: "Sources/Pen/CellularBackoff.swift", insertions: 24, deletions: 6),
            ],
            aheadCount: 1,
            behindCount: 0,
            aheadOfDefaultCount: 2,
            pr: ThreadGitPullRequestInfo(
                number: 6540,
                state: "open",
                url: "https://github.com/goat-si/pen/pull/6540",
                title: "WIP: Stream cursor reconnection backoff on slow cellular links",
                repository: "goat-si/pen",
                projectId: PreviewGoatCoreFixtures.unrecordedProjectID
            ),
            sourceControlProviderKind: .github,
            worktreePath: "/Users/dev/pen/worktrees/feat-cellular-backoff",
            projectId: PreviewGoatCoreFixtures.unrecordedProjectID,
            repository: "goat-si/pen",
            linkedPullRequests: [
                ThreadGitLinkedPullRequest(
                    repository: "goat-si/pen",
                    number: 6540,
                    url: "https://github.com/goat-si/pen/pull/6540",
                    title: "WIP: Stream cursor reconnection backoff on slow cellular links",
                    state: "open",
                    isDraft: true,
                    checksState: "pending",
                    additions: 148,
                    deletions: 22,
                    isWatching: true,
                    hasConflicts: false,
                    source: "branch",
                    stackSize: 2,
                    depth: 0,
                    projectId: PreviewGoatCoreFixtures.unrecordedProjectID
                ),
                ThreadGitLinkedPullRequest(
                    repository: "goat-si/pen",
                    number: 6538,
                    url: "https://github.com/goat-si/pen/pull/6538",
                    title: "feat(pen): Reconnect jitter state machine",
                    state: "open",
                    isDraft: false,
                    checksState: "passing",
                    additions: 94,
                    deletions: 18,
                    isWatching: false,
                    hasConflicts: false,
                    source: "stack",
                    stackSize: 2,
                    depth: 1,
                    projectId: PreviewGoatCoreFixtures.unrecordedProjectID
                ),
            ],
            capabilities: ThreadGitCapabilities()
        )
    }

    /// Clean, 2-commits-ahead demo thread whose Push action hits a realistic non-fast-forward rejection.
    static func samplePushRejectedGitStatus() -> ThreadGitStatusSnapshot {
        ThreadGitStatusSnapshot(
            isRepo: true,
            refName: "feat/tailscale-route-probe",
            isDefaultRef: false,
            hasPrimaryRemote: true,
            hasUpstream: true,
            hasWorkingTreeChanges: false,
            workingTreeFiles: [],
            aheadCount: 2,
            behindCount: 0,
            aheadOfDefaultCount: 2,
            pr: nil,
            sourceControlProviderKind: .github,
            worktreePath: "/Users/dev/pen/worktrees/feat-tailscale-route-probe",
            projectId: PreviewGoatCoreFixtures.penProjectID,
            repository: "goat-si/pen",
            linkedPullRequests: [],
            capabilities: ThreadGitCapabilities()
        )
    }

    static func sampleDirtyGitStatus(
        refName: String = "feat/ios-review-git",
        worktreePath: String? = "/Users/dev/goat/worktrees/feat-ios-review-git",
        projectId: String? = PreviewGoatCoreFixtures.goatProjectID,
        repository: String? = "goat-si/goat"
    ) -> ThreadGitStatusSnapshot {
        ThreadGitStatusSnapshot(
            isRepo: true,
            refName: refName,
            isDefaultRef: false,
            hasPrimaryRemote: true,
            hasUpstream: true,
            hasWorkingTreeChanges: true,
            workingTreeFiles: [
                ThreadGitWorkingTreeFile(path: "Sources/Features/Review/ThreadReviewScreen.swift", insertions: 14, deletions: 4),
                ThreadGitWorkingTreeFile(path: "Tests/GoatMobileiOSTests/ThreadReviewTests.swift", insertions: 18, deletions: 0),
            ],
            aheadCount: 1,
            behindCount: 0,
            aheadOfDefaultCount: 2,
            pr: nil,
            sourceControlProviderKind: .github,
            worktreePath: worktreePath,
            projectId: projectId,
            repository: repository,
            capabilities: ThreadGitCapabilities()
        )
    }

    /// Single shared fallback for unseeded Preview threads (`P14B-06`) so `loadThreadChrome` and `loadThreadGitStatus`
    /// always read the same branch, file counts, ahead/behind counts, and project identity.
    static func sampleUnseededGitStatus(
        projectId: String?,
        repository: String?
    ) -> ThreadGitStatusSnapshot {
        sampleDirtyGitStatus(
            refName: "goat/thread-chrome",
            worktreePath: "/Users/dev/goat/worktrees/goat-thread-chrome",
            projectId: projectId,
            repository: repository
        )
    }

    static func sampleCleanMainNoOriginStatus() -> ThreadGitStatusSnapshot {
        ThreadGitStatusSnapshot(
            isRepo: true,
            refName: "main",
            isDefaultRef: true,
            hasPrimaryRemote: false,
            hasUpstream: false,
            hasWorkingTreeChanges: false,
            workingTreeFiles: [],
            aheadCount: 0,
            behindCount: 0,
            aheadOfDefaultCount: 0,
            pr: nil,
            sourceControlProviderKind: .github,
            worktreePath: nil,
            capabilities: ThreadGitCapabilities()
        )
    }

    static func sampleBranches() -> [ThreadGitBranchEntry] {
        [
            ThreadGitBranchEntry(
                name: "feat/ios-review-git",
                current: true,
                isDefault: false,
                isRemote: false,
                worktreePath: "/Users/dev/goat/worktrees/feat-ios-review-git"
            ),
            ThreadGitBranchEntry(
                name: "main",
                current: false,
                isDefault: true,
                isRemote: false,
                worktreePath: nil
            ),
            ThreadGitBranchEntry(
                name: "feat/other-worktree",
                current: false,
                isDefault: false,
                isRemote: false,
                worktreePath: "/Users/dev/goat/worktrees/other"
            ),
            ThreadGitBranchEntry(
                name: "fix/composer-drafts",
                current: false,
                isDefault: false,
                isRemote: false,
                worktreePath: nil
            ),
        ]
    }

    static func sampleReviewSections() -> [ThreadReviewSectionPayload] {
        let samplePatch = """
        diff --git a/Sources/Features/Review/ThreadReviewScreen.swift b/Sources/Features/Review/ThreadReviewScreen.swift
        index 1111111..2222222 100644
        --- a/Sources/Features/Review/ThreadReviewScreen.swift
        +++ b/Sources/Features/Review/ThreadReviewScreen.swift
        @@ -12,6 +12,9 @@ public struct ThreadReviewScreen: View {
             let ref: GoatThreadRef
             @State private var viewModel: ThreadReviewViewModel
        -    let legacyTitle = "Diff Viewer"
        +    var headerTitle: String {
        +        viewModel.selectedSection?.title ?? "Review changes"
        +    }
             public var body: some View {
                 content
             }
        diff --git a/Tests/GoatMobileiOSTests/ThreadReviewTests.swift b/Tests/GoatMobileiOSTests/ThreadReviewTests.swift
        new file mode 100644
        index 0000000..3333333
        --- /dev/null
        +++ b/Tests/GoatMobileiOSTests/ThreadReviewTests.swift
        @@ -0,0 +1,5 @@
        +import XCTest
        +
        +final class ThreadReviewTests: XCTestCase {
        +    func testEmptyStateMatchesRN() {}
        +}
        """

        let turnPatch = """
        diff --git a/Sources/Features/Review/ThreadReviewScreen.swift b/Sources/Features/Review/ThreadReviewScreen.swift
        index 1111111..2222222 100644
        --- a/Sources/Features/Review/ThreadReviewScreen.swift
        +++ b/Sources/Features/Review/ThreadReviewScreen.swift
        @@ -12,4 +12,6 @@ public struct ThreadReviewScreen: View {
             let ref: GoatThreadRef
        -    let legacyTitle = "Diff Viewer"
        +    var headerTitle: String {
        +        viewModel.selectedSection?.title ?? "Review changes"
        +    }
         }
        """

        return [
            ThreadReviewSectionPayload(
                id: "turn:2",
                kind: .turn,
                title: "Turn 2",
                subtitle: "1 file changed",
                diff: turnPatch,
                diffHash: "turn-2-hash"
            ),
            ThreadReviewSectionPayload(
                id: "git:branch-range",
                kind: .branchRange,
                title: "Changes",
                subtitle: "main ... feat/ios-review-git",
                diff: samplePatch,
                diffHash: "branch-range-hash",
                files: [
                    ThreadReviewFileStat(path: "Sources/Features/Review/ThreadReviewScreen.swift", additions: 3, deletions: 1),
                    ThreadReviewFileStat(path: "Tests/GoatMobileiOSTests/ThreadReviewTests.swift", additions: 5, deletions: 0),
                ],
                baseRef: "main",
                headRef: "feat/ios-review-git"
            ),
            ThreadReviewSectionPayload(
                id: "git:working-tree",
                kind: .workingTree,
                title: "Working tree",
                subtitle: "Staged, unstaged, and untracked files",
                diff: samplePatch,
                diffHash: "working-tree-hash",
                files: [
                    ThreadReviewFileStat(path: "Sources/Features/Review/ThreadReviewScreen.swift", additions: 3, deletions: 1),
                    ThreadReviewFileStat(path: "Tests/GoatMobileiOSTests/ThreadReviewTests.swift", additions: 5, deletions: 0),
                ]
            ),
        ]
    }
}
