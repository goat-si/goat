import Foundation

extension ThreadGitLinkedPullRequest {
    var checks: PrCheckRollupState {
        switch checksState {
        case "passing": .passing
        case "failing": .failing
        case "pending": .pending
        case "cancelled": .cancelled
        default: .empty
        }
    }

    /// Git status knows a link's name and state. thread_pull_request adds checks, review, author, stack and time.
    func adding(_ record: ThreadLinkedPullRequestRecord) -> ThreadGitLinkedPullRequest {
        ThreadGitLinkedPullRequest(
            repository: repository, number: number, url: url, title: record.title ?? title,
            state: record.state.map { $0 == .draft ? "open" : $0.rawValue.lowercased() } ?? state,
            isDraft: record.isDraft || record.state == .draft,
            checksState: record.checksState == .empty ? checksState : record.checksState.rawValue,
            additions: record.additions + record.deletions > 0 ? record.additions : additions,
            deletions: record.additions + record.deletions > 0 ? record.deletions : deletions,
            isWatching: isWatching, hasConflicts: hasConflicts || record.mergeability == .conflicting, source: source,
            stackSize: record.stack?.total ?? stackSize, depth: max(depth, record.depth), projectId: projectId ?? record.projectId,
            author: record.author, reviewDecision: record.reviewDecision, updatedAtMs: record.updatedAtMs
        )
    }

    static func adding(_ records: [ThreadLinkedPullRequestRecord], to links: [ThreadGitLinkedPullRequest]) -> [ThreadGitLinkedPullRequest] {
        func key(_ url: String) -> String { url.lowercased() }
        let byURL = Dictionary(records.map { (key($0.url), $0) }, uniquingKeysWith: { first, _ in first })
        return links.map { link in byURL[key(link.url)].map(link.adding) ?? link }
    }
}
