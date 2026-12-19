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
        worktreePath: String? = nil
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
            projectId: current.projectId,
            repository: current.repository,
            linkedPullRequests: current.linkedPullRequests,
            capabilities: current.capabilities
        )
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
}
