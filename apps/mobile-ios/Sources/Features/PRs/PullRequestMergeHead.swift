import Foundation

extension PullRequestMutationAction {
    /// A merge that names no commit takes whatever the branch holds by then. So does a merge queue, and auto-merge, which merges
    /// at once when the pull request is ready (mergesWithoutHead, PullRequestMergeHead.kt).
    var mergesWithoutHead: Bool {
        switch self {
        case .enableAutoMerge: true
        case .merge(_, let head): head?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ?? true
        default: false
        }
    }
}

extension PullRequestRoutingClient {
    /// The pull request as its forge has it now. An ordinary read may be answered from what the computer kept, which does not know a
    /// new commit. It asks the way every other read does, because a computer behind another one answers only through a thread.
    func rereadPullRequest(_ target: GoatPullRequestTarget) async throws -> PullRequestDetailRecord {
        guard let live = WorkspaceViewModel.unwrapReadyLiveClient(underlying) else {
            let reference = PullRequestReference(projectId: target.projectId, repository: target.repository, number: target.number, host: target.host)
            try await invalidatePullRequests(environmentID: target.environmentId, reference: reference)
            return try await loadPullRequestDetailV2(target: target)
        }
        let (detail, routedFrom) = try await executeRoutedRead(target: target) { try await live.loadPullRequestDetailV2(target: $0, refresh: true) }
        return routedFrom.map { Self.normalizeDetail(detail, for: target, identity: $0.1) } ?? detail
    }
}
