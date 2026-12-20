import Foundation

extension PreviewGoatCoreClient {
    public func loadPullRequestList(request: PullRequestListRequest) async throws -> PullRequestListPage {
        try checkForcedError()
        return lock.withLock {
            let envs = [
                PullRequestEnvironmentOption(id: "mac-studio", label: "mac-studio", isConnected: true),
                PullRequestEnvironmentOption(id: "cc-linux-01", label: "cc-linux-01", isConnected: true),
            ]
            let projects = [
                PullRequestProjectOption(environmentId: "mac-studio", projectId: "proj-goat", name: "goat"),
                PullRequestProjectOption(environmentId: "cc-linux-01", projectId: "proj-pen", name: "pen"),
            ]
            let scoped = prV2State.entries.filter { entry in
                if let envID = request.environmentId, !envID.isEmpty, entry.environmentId != envID { return false }
                return true
            }
            let authors = Array(Set(prV2State.entries.compactMap { $0.author?.login })).sorted()
            return PullRequestListPage(
                items: scoped,
                nextCursor: nil,
                environments: envs,
                projects: projects,
                labelFacets: prV2State.labelCatalog,
                authorFacets: authors,
                errors: [],
                hasProviders: true
            )
        }
    }

    public func loadPullRequestListStats(environmentID: String, refs: [PullRequestReference]) async throws -> [String: PullRequestDiffCounts] {
        try checkForcedError()
        return lock.withLock {
            var map: [String: PullRequestDiffCounts] = [:]
            for ref in refs {
                if let entry = prV2State.entries.first(where: { $0.repository == ref.repository && $0.number == ref.number }) {
                    map[ref.key] = PullRequestDiffCounts(additions: entry.additions, deletions: entry.deletions, changedFiles: entry.changedFiles)
                }
            }
            return map
        }
    }

    public func invalidatePullRequests(environmentID: String, reference: PullRequestReference?) async throws {
        try checkForcedError()
    }

    public func searchPullRequestFilterOptions(request: PullRequestFilterOptionsRequest) async throws -> PullRequestFilterOptionsResult {
        try checkForcedError()
        return lock.withLock {
            let needle = request.query.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            switch request.kind {
            case .labels:
                let matched = prV2State.labelCatalog
                    .filter { needle.isEmpty || $0.name.lowercased().contains(needle) }
                    .map { PullRequestFilterOptionItem(value: $0.name, label: $0.name, subtitle: $0.description, color: $0.color) }
                return PullRequestFilterOptionsResult(items: matched)
            case .authors:
                let matched = prV2State.reviewerCatalog
                    .filter { !$0.isTeam && (needle.isEmpty || $0.login.lowercased().contains(needle) || ($0.name?.lowercased().contains(needle) ?? false)) }
                    .map { PullRequestFilterOptionItem(value: $0.login, label: $0.login, subtitle: $0.name, avatarUrl: $0.avatarUrl) }
                return PullRequestFilterOptionsResult(items: matched)
            case .references:
                let matched = prV2State.entries
                    .filter { needle.isEmpty || "#\($0.number)".contains(needle) || $0.title.lowercased().contains(needle) }
                    .map { PullRequestFilterOptionItem(value: "#\($0.number)", label: "#\($0.number)", subtitle: $0.title, stateBadge: $0.state.rawValue) }
                return PullRequestFilterOptionsResult(items: matched)
            }
        }
    }

    public func loadPullRequestDetailV2(target: GoatPullRequestTarget) async throws -> PullRequestDetailRecord {
        try checkForcedError()
        try verifyPreviewExpectedAccount(for: target)
        return try lock.withLock {
            let key = prV2State.ensureDemoGitCreatedPullRequest(for: target, reviewAndGit: reviewAndGit)
            if let existing = prV2State.detailsByKey[key] { return existing }
            throw GoatCoreError.rpcFailure(message: "Pull request #\(target.number) not found.")
        }
    }

    public func loadPullRequestChecks(target: GoatPullRequestTarget) async throws -> [PrCheckRunItem] {
        try checkForcedError()
        return try await loadPullRequestDetailV2(target: target).checks
    }

    public func loadPullRequestActivity(target: GoatPullRequestTarget) async throws -> PullRequestActivityRecord {
        try checkForcedError()
        try verifyPreviewExpectedAccount(for: target)
        return lock.withLock {
            let key = prV2State.ensureDemoGitCreatedPullRequest(for: target, reviewAndGit: reviewAndGit)
            return prV2State.activitiesByKey[key] ?? prV2State.activitiesByKey.values.first ?? PullRequestActivityRecord()
        }
    }

    public func loadPullRequestDiff(target: GoatPullRequestTarget, commit: String?, cursor: String?) async throws -> PullRequestDiffPage {
        try checkForcedError()
        try verifyPreviewExpectedAccount(for: target)
        return lock.withLock {
            let key = prV2State.ensureDemoGitCreatedPullRequest(for: target, reviewAndGit: reviewAndGit)
            let pages = prV2State.diffsByKey[key] ?? prV2State.diffsByKey.values.first ?? []
            if cursor == "page-2", pages.count > 1 { return pages[1] }
            return pages.first ?? PullRequestDiffPage(headSha: "0000000", files: [])
        }
    }

    public func loadPullRequestWithheldDiff(target: GoatPullRequestTarget, path: String, revision: String?) async throws -> DiffFileDetail {
        try checkForcedError()
        try verifyPreviewExpectedAccount(for: target)
        return try lock.withLock {
            let key = prV2State.canonicalKey(for: target)
            if let file = prV2State.withheldByKey[key]?[path] { return file }
            throw GoatCoreError.rpcFailure(message: "Couldn't load diff for \(path).")
        }
    }

    public func loadPullRequestChangeBreakdown(target: GoatPullRequestTarget) async throws -> [PullRequestChangeBreakdownItem] {
        try checkForcedError()
        try verifyPreviewExpectedAccount(for: target)
        return [
            PullRequestChangeBreakdownItem(label: "Code", additions: 342, deletions: 78),
            PullRequestChangeBreakdownItem(label: "Tests", additions: 60, deletions: 11),
            PullRequestChangeBreakdownItem(label: "Docs", additions: 10, deletions: 0),
        ]
    }

    public func loadPullRequestFilesViewed(target: GoatPullRequestTarget) async throws -> Set<String> {
        try checkForcedError()
        try verifyPreviewExpectedAccount(for: target)
        return lock.withLock { prV2State.viewedByKey[prV2State.canonicalKey(for: target)] ?? [] }
    }

    public func setPullRequestFilesViewed(target: GoatPullRequestTarget, updates: [String: Bool]) async throws -> Set<String> {
        try checkForcedError()
        try verifyPreviewExpectedAccount(for: target)
        return lock.withLock {
            let key = prV2State.canonicalKey(for: target)
            var set = prV2State.viewedByKey[key] ?? []
            for (path, viewed) in updates {
                if viewed { set.insert(path) } else { set.remove(path) }
            }
            prV2State.viewedByKey[key] = set
            return set
        }
    }

    public func loadPullRequestStack(target: GoatPullRequestTarget) async throws -> PullRequestStackRecord? {
        try checkForcedError()
        try verifyPreviewExpectedAccount(for: target)
        return lock.withLock {
            let key = prV2State.ensureDemoGitCreatedPullRequest(for: target, reviewAndGit: reviewAndGit)
            return prV2State.stacksByKey[key]
        }
    }

    public func loadPullRequestLinkedThreads(target: GoatPullRequestTarget) async throws -> [PullRequestLinkedThread] {
        try checkForcedError()
        return lock.withLock {
            let key = prV2State.ensureDemoGitCreatedPullRequest(for: target, reviewAndGit: reviewAndGit)
            return prV2State.linkedThreadsByKey[key] ?? []
        }
    }

    public func loadPullRequestReviewGuide(target: GoatPullRequestTarget) async throws -> PullRequestReviewGuideEnvelope {
        try checkForcedError()
        return lock.withLock {
            let key = prV2State.ensureDemoGitCreatedPullRequest(for: target, reviewAndGit: reviewAndGit)
            if let env = prV2State.guidesByKey[key] { return env }
            let sha = prV2State.detailsByKey[key]?.entry.headSha ?? "4f1c2a9"
            return PullRequestReviewGuideEnvelope(enabled: true, canWrite: true, currentHeadSha: sha, guide: nil, runState: .idle)
        }
    }

    public func generatePullRequestReviewGuide(target: GoatPullRequestTarget) async throws -> PullRequestReviewGuideEnvelope {
        try checkForcedError()
        return try await loadPullRequestReviewGuide(target: target)
    }

}

extension PreviewGoatCoreClient: PullRequestRoutingVerifying {
    static let previewRoutingAccountID = "preview-account-1"

    func verifyPreviewExpectedAccount(for target: GoatPullRequestTarget) throws {
        if let expected = target.expectedAccountId, expected != Self.previewRoutingAccountID {
            throw GoatCoreError.rpcFailure(message: "Pull request routing account mismatch.")
        }
    }

    public func loadPullRequestRoutingOrigin(target: GoatPullRequestTarget) async throws -> PullRequestRoutingOriginIdentity? {
        try checkForcedError()
        return lock.withLock {
            let key = prV2State.ensureDemoGitCreatedPullRequest(for: target, reviewAndGit: reviewAndGit)
            let detail = prV2State.detailsByKey[key]
            let host = target.host ?? detail?.entry.host ?? "github.com"
            return PullRequestRoutingOriginIdentity(
                provider: detail?.entry.providerName.lowercased() ?? "github",
                host: host,
                accountId: Self.previewRoutingAccountID,
                projectTitle: detail?.entry.projectName
            )
        }
    }

    public func loadPullRequestRoutingIdentity(environmentID: String, host: String) async throws -> PullRequestRoutingAccountIdentity? {
        try checkForcedError()
        return lock.withLock {
            guard snapshot.machines.contains(where: { $0.id == environmentID }) else { return nil }
            return PullRequestRoutingAccountIdentity(
                provider: "github",
                host: host,
                accountId: Self.previewRoutingAccountID
            )
        }
    }

    public func reportPullRequestRoutedState(target: GoatPullRequestTarget, state: PrState, isDraft: Bool) async {}
}
