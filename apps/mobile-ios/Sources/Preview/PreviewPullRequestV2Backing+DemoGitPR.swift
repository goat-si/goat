import Foundation

extension PreviewPullRequestV2Backing {
    /// Coordinated read-only with `PreviewGoatCoreClient+ReviewAndGit.swift` (`.createPR` / `.commitPushPR`).
    static let demoGitCreatedPRNumber = 6599
    static let demoGitCreatedPRRepository = "goat-si/goat"

    /// Ensures a PR created by the Preview Git `.createPR` / `.commitPushPR` demo action (`#6599`)
    /// is present in `prV2State` using only fields the live host client carries, so tapping
    /// "Open PR" on the Git action toast loads the PR instead of failing with not found.
    @discardableResult
    func ensureDemoGitCreatedPullRequest(
        for target: GoatPullRequestTarget,
        reviewAndGit: PreviewReviewAndGitBacking
    ) -> String {
        let existingKey = canonicalKey(for: target)
        let matched = matchedDemoGitPR(for: target, reviewAndGit: reviewAndGit)
        let isKnownDemoGitPR = matched != nil
            || (target.number == Self.demoGitCreatedPRNumber
                && target.repository.caseInsensitiveCompare(Self.demoGitCreatedPRRepository) == .orderedSame)

        guard isKnownDemoGitPR else { return existingKey }

        if detailsByKey[existingKey] != nil {
            return existingKey
        }

        let environmentId = target.environmentId.isEmpty ? "mac-studio" : target.environmentId
        let projectId = target.projectId.isEmpty ? "proj-goat" : target.projectId
        let repository = target.repository.isEmpty ? Self.demoGitCreatedPRRepository : target.repository
        let headBranch = matched?.status.refName ?? "feat/ios-review-git"
        let title = matched?.pr.title ?? "Updates on \(headBranch)"
        let url = matched?.pr.url ?? "https://github.com/\(repository)/pull/\(target.number)"
        let headSha = "6599a1b2c3d4e5f60718293a4b5c6d7e8f9a0b1c"
        let nowMs: UInt64 = 1_766_100_000_000
        let files = matched?.status.workingTreeFiles ?? []
        let additions = files.reduce(0) { $0 + $1.insertions }
        let deletions = files.reduce(0) { $0 + $1.deletions }
        let canWrite = matched?.status.capabilities.canWriteSourceControl ?? true

        let entry = PullRequestListEntry(
            environmentId: environmentId,
            environmentLabel: environmentId,
            projectId: projectId,
            projectName: nil,
            repository: repository,
            number: target.number,
            host: target.host ?? "github.com",
            providerName: "GitHub",
            title: title,
            url: url,
            state: .open,
            isDraft: false,
            mergeability: .mergeable,
            author: nil,
            headBranch: headBranch,
            baseBranch: "main",
            headSha: headSha,
            labels: [],
            checksState: .empty,
            reviewDecision: .none,
            viewerReviewRequested: false,
            viewerIsAuthor: true,
            additions: additions,
            deletions: deletions,
            changedFiles: files.count,
            stack: nil,
            createdAtMs: nowMs,
            updatedAtMs: nowMs,
            canWrite: canWrite
        )

        let key = entry.target.storageKey
        detailsByKey[key] = PullRequestDetailRecord(
            entry: entry,
            body: "",
            checks: [],
            checksUrl: "\(url)/checks",
            reviewers: [],
            maintainerCanModify: true,
            autoMergeMethod: nil,
            mergeBlockedReason: nil,
            behindBy: matched?.status.behindCount ?? 0,
            reactions: [],
            capabilities: PullRequestCapabilities(deleteBranch: false, canWrite: canWrite),
            isConnected: true
        )
        activitiesByKey[key] = PullRequestActivityRecord()
        diffsByKey[key] = [PullRequestDiffPage(headSha: headSha, files: [])]
        withheldByKey[key] = [:]
        if let threadId = matched?.threadId {
            linkedThreadsByKey[key] = [
                PullRequestLinkedThread(id: threadId, environmentId: environmentId, title: threadId),
            ]
        } else {
            linkedThreadsByKey[key] = []
        }
        return key
    }

    private func matchedDemoGitPR(
        for target: GoatPullRequestTarget,
        reviewAndGit: PreviewReviewAndGitBacking
    ) -> (threadId: String, status: ThreadGitStatusSnapshot, pr: ThreadGitPullRequestInfo)? {
        if let threadId = target.threadId,
           let status = reviewAndGit.statusByThread[threadId],
           let pr = status.pr,
           pr.number == target.number {
            return (threadId, status, pr)
        }
        for (threadId, status) in reviewAndGit.statusByThread {
            if let pr = status.pr, pr.number == target.number {
                return (threadId, status, pr)
            }
        }
        return nil
    }
}
