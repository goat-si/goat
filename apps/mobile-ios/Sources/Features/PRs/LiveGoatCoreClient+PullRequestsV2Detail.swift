import Foundation

/// Detail, checks, activity, diff, viewed-files, stack, linked threads, and review-guide RPCs
/// for `LiveGoatCoreClient` (split from `LiveGoatCoreClient+PullRequestsV2.swift`).
extension LiveGoatCoreClient {
    public func loadPullRequestDetailV2(target: GoatPullRequestTarget) async throws -> PullRequestDetailRecord {
        try await loadPullRequestDetailV2(target: target, refresh: false)
    }

    func loadPullRequestDetailV2(
        target: GoatPullRequestTarget,
        refresh: Bool
    ) async throws -> PullRequestDetailRecord {
        let (panel, cwd, rawThreadID) = try prTargetContext(target)
        let wirePR = pullRequestWireTarget(target)
        var getPayload: [String: Any] = [
            "cwd": cwd,
            "pullRequest": wirePR,
            "includeDetail": true,
        ]
        if refresh { getPayload["refresh"] = true }
        let capsPayload: [String: Any] = [
            "cwd": cwd,
            "pullRequest": wirePR,
        ]

        async let detailRawTask = performPullRequestRPC(
            panel: panel,
            method: "pull_request_get",
            payload: getPayload,
            threadID: rawThreadID
        )
        async let capsRawTask: String? = try? await performPullRequestRPC(
            panel: panel,
            method: "pull_request_capabilities",
            payload: capsPayload,
            threadID: rawThreadID
        )

        let raw = try await detailRawTask
        let capsRaw = await capsRawTask
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let capsRoot = capsRaw.flatMap { LiveGoatCoreClientProjections.parseJSONObject($0) }
        let envLabel = resolvedEnvironmentLabel(for: panel)
        let scopeCanWrite = scopeCanWritePullRequests(transportEnvironmentID: panel.transportEnvironmentID)
        let scopeCanWatch = scopeCanWatchPullRequests(transportEnvironmentID: panel.transportEnvironmentID)
        return Self.parsePullRequestDetailRecord(
            root,
            target: target,
            environmentLabel: envLabel,
            capabilitiesRoot: capsRoot,
            scopeCanWrite: scopeCanWrite,
            scopeCanWatch: scopeCanWatch
        )
    }

    public func loadPullRequestChecks(target: GoatPullRequestTarget) async throws -> [PrCheckRunItem] {
        let detail = try await loadPullRequestDetailV2(target: target)
        return detail.checks
    }

    public func loadPullRequestActivity(target: GoatPullRequestTarget) async throws -> PullRequestActivityRecord {
        let (panel, cwd, rawThreadID) = try prTargetContext(target)
        let raw = try await performPullRequestRPC(
            panel: panel,
            method: "pull_request_timeline",
            payload: ["cwd": cwd, "pullRequest": pullRequestWireTarget(target)],
            threadID: rawThreadID
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        return Self.parsePullRequestActivityRecord(root)
    }

    public func loadPullRequestDiff(
        target: GoatPullRequestTarget,
        commit: String?,
        cursor: String?
    ) async throws -> PullRequestDiffPage {
        let (panel, cwd, rawThreadID) = try prTargetContext(target)
        var payload: [String: Any] = [
            "cwd": cwd,
            "pullRequest": pullRequestWireTarget(target),
        ]
        if let commit, !commit.isEmpty { payload["commit"] = commit }
        if let cursor, !cursor.isEmpty { payload["cursor"] = cursor }
        let raw = try await performPullRequestRPC(
            panel: panel,
            method: "pull_request_diff",
            payload: payload,
            threadID: rawThreadID
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        return Self.parsePullRequestDiffPage(root)
    }

    public func loadPullRequestWithheldDiff(
        target: GoatPullRequestTarget,
        path: String,
        revision: String?
    ) async throws -> DiffFileDetail {
        let (panel, cwd, rawThreadID) = try prTargetContext(target)
        var payload: [String: Any] = [
            "cwd": cwd,
            "pullRequest": pullRequestWireTarget(target),
            "path": path,
        ]
        // `ClientFrame::PullRequestDiff.revision` is `PullRequestDiffRevision { baseSha, headSha }`
        // (`crates/goat2-contracts/src/forge_pr.rs:448-455`); never send a bare String.
        if let revisionObj = Self.parsePullRequestDiffRevisionObject(revision) {
            payload["revision"] = revisionObj
        }
        let raw = try await performPullRequestRPC(
            panel: panel,
            method: "pull_request_diff",
            payload: payload,
            threadID: rawThreadID
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let page = Self.parsePullRequestDiffPage(root)
        if let match = page.files.first(where: { $0.summary.path == path }) ?? page.files.first {
            return match
        }
        return DiffFileDetail(summary: DiffFileSummaryItem(path: path, status: .modified, additions: 0, deletions: 0), hunks: [])
    }

    public func loadPullRequestChangeBreakdown(
        target: GoatPullRequestTarget
    ) async throws -> [PullRequestChangeBreakdownItem] {
        let page = try await loadPullRequestDiff(target: target, commit: nil, cursor: nil)
        var byDir: [String: (add: Int, del: Int)] = [:]
        let rootLabel = GoatL10n.sourceText("Root")
        for file in page.files {
            let comps = file.summary.path.split(separator: "/")
            let bucket = comps.count > 1 ? String(comps[0]) : rootLabel
            var cur = byDir[bucket] ?? (0, 0)
            cur.add += file.summary.additions
            cur.del += file.summary.deletions
            byDir[bucket] = cur
        }
        return byDir.map { PullRequestChangeBreakdownItem(label: $0.key, additions: $0.value.add, deletions: $0.value.del) }
            .sorted { ($0.additions + $0.deletions) > ($1.additions + $1.deletions) }
    }

    public func loadPullRequestFilesViewed(target: GoatPullRequestTarget) async throws -> Set<String> {
        let (panel, cwd, rawThreadID) = try prTargetContext(target)
        let raw = try await performPullRequestRPC(
            panel: panel,
            method: "pull_request_viewed_files",
            payload: ["cwd": cwd, "pullRequest": pullRequestWireTarget(target)],
            threadID: rawThreadID
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let container = (root["pullRequestViewedFiles"] as? [String: Any]) ?? root
        if let filesArr = container["files"] as? [[String: Any]] {
            return Set(filesArr.compactMap { entry -> String? in
                guard let path = entry["path"] as? String, !path.isEmpty,
                      (entry["state"] as? String)?.lowercased() == "viewed" else { return nil }
                return path
            })
        }
        return Set((container["paths"] as? [String]) ?? (container["viewedFiles"] as? [String]) ?? [])
    }

    public func setPullRequestFilesViewed(
        target: GoatPullRequestTarget,
        updates: [String: Bool]
    ) async throws -> Set<String> {
        let (panel, cwd, rawThreadID) = try prTargetContext(target)
        let pairs = Array(updates)
        try await Self.runBoundedThrowing(pairs) { [weak self] (path, viewed) in
            guard let self else { return }
            _ = try await self.performPullRequestRPC(
                panel: panel,
                method: "pull_request_set_file_viewed",
                payload: ["cwd": cwd, "pullRequest": self.pullRequestWireTarget(target), "input": ["path": path, "viewed": viewed]],
                threadID: rawThreadID
            )
        }
        return try await loadPullRequestFilesViewed(target: target)
    }

    public func loadPullRequestStack(target: GoatPullRequestTarget) async throws -> PullRequestStackRecord? {
        let detail = try await loadPullRequestDetailV2(target: target)
        guard let pos = detail.entry.stack, pos.total > 1 else { return nil }
        return PullRequestStackRecord(
            number: target.number,
            baseBranch: detail.entry.baseBranch,
            layers: [
                PullRequestStackLayer(
                    projectId: target.projectId,
                    repository: target.repository,
                    number: target.number,
                    title: detail.entry.title,
                    headBranch: detail.entry.headBranch,
                    headSha: detail.entry.headSha,
                    state: detail.entry.state,
                    isDraft: detail.entry.isDraft,
                    position: pos.position,
                    total: pos.total,
                    isCurrent: true
                ),
            ],
            isFresh: true
        )
    }

    public func loadPullRequestLinkedThreads(target: GoatPullRequestTarget) async throws -> [PullRequestLinkedThread] {
        let (panel, cwd, rawThreadID) = try prTargetContext(target)
        let raw = try await performPullRequestRPC(
            panel: panel,
            method: "pull_request_linked_threads",
            payload: ["cwd": cwd, "pullRequest": pullRequestWireTarget(target)],
            threadID: rawThreadID
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let container = (root["pullRequestLinkedThreads"] as? [String: Any]) ?? root
        let arr = (container["threads"] as? [[String: Any]]) ?? []
        return arr.compactMap { row in
            guard let id = (row["id"] as? String) ?? (row["threadId"] as? String), !id.isEmpty else { return nil }
            let archivedAt = (row["archivedAt"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
            let isArchived = (archivedAt != nil && !(archivedAt?.isEmpty ?? true))
                || (row["isArchived"] as? Bool) ?? (row["archived"] as? Bool) ?? false
            return PullRequestLinkedThread(
                id: id,
                environmentId: panel.logicalEnvironmentID,
                title: (row["title"] as? String) ?? GoatL10n.sourceText("Thread"),
                isSettled: (row["settled"] as? Bool) ?? (row["isSettled"] as? Bool) ?? false,
                isArchived: isArchived
            )
        }
    }

    public func loadPullRequestReviewGuide(target: GoatPullRequestTarget) async throws -> PullRequestReviewGuideEnvelope {
        let detail = try await loadPullRequestDetailV2(target: target)
        return PullRequestReviewGuideEnvelope(
            enabled: false,
            canWrite: false,
            currentHeadSha: detail.entry.headSha,
            guide: nil,
            runState: .idle
        )
    }

    public func generatePullRequestReviewGuide(target: GoatPullRequestTarget) async throws -> PullRequestReviewGuideEnvelope {
        _ = target
        throw GoatCoreError.rpcFailure(message: "Review guides are not supported on this host yet.")
    }
}
