import Foundation

/// Live Pull Requests V2 RPC bindings (all 33 methods in `GoatCoreClientProtocol+PullRequestsV2.swift`
/// plus `PullRequestRoutingVerifying`) on `LiveGoatCoreClient`, aligned with `crates/goat2-contracts`
/// closed `ClientFrame` schemas (`pull_request_*`, `thread_pull_request`, `forge_providers`).
extension LiveGoatCoreClient {
    // MARK: - Helpers

    func pullRequestCwd(environmentID: String, projectID: String?) -> String {
        if let projectID, !projectID.isEmpty,
           let proj = frames.catalog.liveProjects(environmentID: environmentID).first(where: { $0.id == projectID }) {
            let root = proj.workspaceRoot.trimmingCharacters(in: .whitespacesAndNewlines)
            if !root.isEmpty {
                return root
            }
        }
        return "."
    }

    func pullRequestWireTarget(_ target: GoatPullRequestTarget) -> [String: Any] {
        var ref: [String: Any] = [
            "repository": target.repository,
            "number": target.number,
        ]
        if let host = target.host, !host.isEmpty {
            ref["host"] = host
        }
        return ref
    }

    private func prTargetEnv(_ target: GoatPullRequestTarget) throws -> String {
        try resolveEnvironmentID(explicit: target.environmentId.isEmpty ? nil : target.environmentId)
    }

    // MARK: - List, Stats, Invalidation & Filter Options

    public func loadPullRequestList(request: PullRequestListRequest) async throws -> PullRequestListPage {
        let state: (order: [String], records: [String: PersistedPairedMachineRecord], statuses: [String: MachineConnectionStatus]) = lock.withLock {
            (machineOrder, pairedMachines, connectionStatusByEnv)
        }
        let targetEnvs: [String]
        if let envID = request.environmentId, !envID.isEmpty {
            targetEnvs = [envID]
        } else {
            targetEnvs = state.order.filter { envID in
                let st = state.statuses[envID] ?? .offline
                return st == .online || st == .degraded
            }
        }
        let envOptions: [PullRequestEnvironmentOption] = state.order.compactMap { id in
            guard let rec = state.records[id] else { return nil }
            let st = state.statuses[id] ?? .offline
            return PullRequestEnvironmentOption(
                id: id,
                label: frames.hostLabel(for: id) ?? rec.displayName,
                isConnected: st == .online || st == .degraded
            )
        }
        var projectOptions: [PullRequestProjectOption] = []
        for id in state.order {
            for proj in frames.catalog.liveProjects(environmentID: id) where !proj.isArchived {
                projectOptions.append(PullRequestProjectOption(environmentId: id, projectId: proj.id, name: proj.title))
            }
        }

        var items: [PullRequestListEntry] = []
        var errors: [String] = []
        var nextCursor: String?
        let envsToQuery = targetEnvs.isEmpty ? [try resolveEnvironmentID(explicit: nil)] : targetEnvs
        for envID in envsToQuery {
            let cwd = pullRequestCwd(environmentID: envID, projectID: request.controls.projectId)
            var payload: [String: Any] = [
                "cwd": cwd,
                "state": request.controls.state.rawValue,
                "involvement": request.controls.involvement.rawValue,
                "limit": max(1, min(50, request.limit)),
            ]
            let trimmedQuery = request.query.trimmingCharacters(in: .whitespacesAndNewlines)
            if !trimmedQuery.isEmpty { payload["query"] = trimmedQuery }
            if let author = request.controls.filters.author, !author.isEmpty { payload["author"] = author }
            if let draft = request.controls.filters.draft { payload["draft"] = (draft == .only) }
            if let review = request.controls.filters.review { payload["review"] = review.rawValue }
            if let checks = request.controls.filters.checks { payload["checks"] = checks.rawValue }
            let labels = request.controls.filters.selectedLabels
            if !labels.isEmpty { payload["labels"] = Array(labels.prefix(10)) }
            if request.refresh { payload["refresh"] = true }
            if let cursor = request.cursor, !cursor.isEmpty { payload["cursor"] = cursor }
            do {
                let raw = try await performCanonicalRPC(
                    environmentID: envID,
                    method: "pull_request_list",
                    paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
                    clientRequestID: UUID().uuidString
                )
                let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
                let envLabel = frames.hostLabel(for: envID) ?? state.records[envID]?.displayName ?? envID
                let parsed = Self.parsePullRequestListResponse(
                    root,
                    environmentID: envID,
                    environmentLabel: envLabel,
                    defaultProjectID: request.controls.projectId ?? ""
                )
                items.append(contentsOf: parsed.items)
                if nextCursor == nil { nextCursor = parsed.nextCursor }
            } catch {
                errors.append(error.localizedDescription)
            }
        }
        let labelFacets = Dictionary(grouping: items.flatMap(\.labels), by: \.name).values.compactMap(\.first)
        let authorFacets = Array(Set(items.compactMap(\.author?.login))).sorted()
        return PullRequestListPage(
            items: items,
            nextCursor: nextCursor,
            environments: envOptions,
            projects: projectOptions,
            labelFacets: labelFacets,
            authorFacets: authorFacets,
            errors: errors,
            hasProviders: true
        )
    }

    public func loadPullRequestListStats(
        environmentID: String,
        refs: [PullRequestReference]
    ) async throws -> [String: PullRequestDiffCounts] {
        let envID = try resolveEnvironmentID(explicit: environmentID.isEmpty ? nil : environmentID)
        var counts: [String: PullRequestDiffCounts] = [:]
        for ref in refs {
            let target = GoatPullRequestTarget(
                environmentId: envID,
                projectId: ref.projectId,
                repository: ref.repository,
                number: ref.number,
                host: ref.host
            )
            if let detail = try? await loadPullRequestDetailV2(target: target) {
                counts[ref.key] = PullRequestDiffCounts(
                    additions: detail.entry.additions,
                    deletions: detail.entry.deletions,
                    changedFiles: detail.entry.changedFiles
                )
            }
        }
        return counts
    }

    public func invalidatePullRequests(environmentID: String, reference: PullRequestReference?) async throws {
        let envID = try resolveEnvironmentID(explicit: environmentID.isEmpty ? nil : environmentID)
        if let reference {
            let cwd = pullRequestCwd(environmentID: envID, projectID: reference.projectId)
            var prRef: [String: Any] = ["repository": reference.repository, "number": reference.number]
            if let host = reference.host, !host.isEmpty { prRef["host"] = host }
            _ = try await performCanonicalRPC(
                environmentID: envID,
                method: "pull_request_get",
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["cwd": cwd, "pullRequest": prRef, "refresh": true]),
                clientRequestID: UUID().uuidString
            )
        } else {
            _ = try await performCanonicalRPC(
                environmentID: envID,
                method: "pull_request_list",
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON([
                    "cwd": ".",
                    "state": "open",
                    "involvement": "all",
                    "limit": 1,
                    "refresh": true,
                ]),
                clientRequestID: UUID().uuidString
            )
        }
    }

    public func searchPullRequestFilterOptions(
        request: PullRequestFilterOptionsRequest
    ) async throws -> PullRequestFilterOptionsResult {
        let envID = try resolveEnvironmentID(explicit: request.environmentIds.first)
        let cwd = pullRequestCwd(environmentID: envID, projectID: request.projectId)
        var payload: [String: Any] = [
            "cwd": cwd,
            "relation": "all",
            "state": "all",
            "limit": 25,
        ]
        let trimmed = request.query.trimmingCharacters(in: .whitespacesAndNewlines)
        if !trimmed.isEmpty { payload["query"] = trimmed }
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "pull_request_search",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let container = (root["pullRequestSearch"] as? [String: Any]) ?? root
        let rawItems = (container["items"] as? [[String: Any]]) ?? (container["pullRequests"] as? [[String: Any]]) ?? []
        var options: [PullRequestFilterOptionItem] = []
        var seen = Set<String>()
        for row in rawItems {
            switch request.kind {
            case .authors:
                let login = ((row["author"] as? [String: Any])?["login"] as? String)
                    ?? (row["author"] as? String)
                    ?? ""
                if !login.isEmpty, seen.insert(login).inserted {
                    options.append(PullRequestFilterOptionItem(value: login, label: login))
                }
            case .labels:
                for lbl in (row["labels"] as? [[String: Any]]) ?? [] {
                    let name = (lbl["name"] as? String) ?? ""
                    if !name.isEmpty, seen.insert(name).inserted {
                        options.append(PullRequestFilterOptionItem(
                            value: name,
                            label: name,
                            color: lbl["color"] as? String
                        ))
                    }
                }
            default:
                let num = (row["number"] as? Int) ?? 0
                let title = (row["title"] as? String) ?? "#\(num)"
                let key = "\(num)"
                if num > 0, seen.insert(key).inserted {
                    options.append(PullRequestFilterOptionItem(value: key, label: "#\(num) \(title)"))
                }
            }
        }
        return PullRequestFilterOptionsResult(items: options, incomplete: false)
    }

    // MARK: - Detail, Checks, Activity, Diff, Viewed, Stack, Linked Threads & Review Guide

    public func loadPullRequestDetailV2(target: GoatPullRequestTarget) async throws -> PullRequestDetailRecord {
        let envID = try prTargetEnv(target)
        let cwd = pullRequestCwd(environmentID: envID, projectID: target.projectId)
        let params = LiveGoatCoreClientProjections.encodeJSON([
            "cwd": cwd,
            "pullRequest": pullRequestWireTarget(target),
            "includeDetail": true,
        ])
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "pull_request_get",
            paramsJSON: params,
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let envLabel = lock.withLock { pairedMachines[envID]?.displayName } ?? frames.hostLabel(for: envID) ?? envID
        return Self.parsePullRequestDetailRecord(root, target: target, environmentLabel: envLabel)
    }

    public func loadPullRequestChecks(target: GoatPullRequestTarget) async throws -> [PrCheckRunItem] {
        let detail = try await loadPullRequestDetailV2(target: target)
        return detail.checks
    }

    public func loadPullRequestActivity(target: GoatPullRequestTarget) async throws -> PullRequestActivityRecord {
        let envID = try prTargetEnv(target)
        let cwd = pullRequestCwd(environmentID: envID, projectID: target.projectId)
        let params = LiveGoatCoreClientProjections.encodeJSON([
            "cwd": cwd,
            "pullRequest": pullRequestWireTarget(target),
        ])
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "pull_request_timeline",
            paramsJSON: params,
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        return Self.parsePullRequestActivityRecord(root)
    }

    public func loadPullRequestDiff(
        target: GoatPullRequestTarget,
        commit: String?,
        cursor: String?
    ) async throws -> PullRequestDiffPage {
        let envID = try prTargetEnv(target)
        let cwd = pullRequestCwd(environmentID: envID, projectID: target.projectId)
        var payload: [String: Any] = [
            "cwd": cwd,
            "pullRequest": pullRequestWireTarget(target),
        ]
        if let commit, !commit.isEmpty { payload["commit"] = commit }
        if let cursor, !cursor.isEmpty { payload["cursor"] = cursor }
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "pull_request_diff",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        return Self.parsePullRequestDiffPage(root)
    }

    public func loadPullRequestWithheldDiff(
        target: GoatPullRequestTarget,
        path: String,
        revision: String?
    ) async throws -> DiffFileDetail {
        let envID = try prTargetEnv(target)
        let cwd = pullRequestCwd(environmentID: envID, projectID: target.projectId)
        var payload: [String: Any] = [
            "cwd": cwd,
            "pullRequest": pullRequestWireTarget(target),
            "path": path,
        ]
        if let revision, !revision.isEmpty { payload["revision"] = revision }
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "pull_request_diff",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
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
        for file in page.files {
            let comps = file.summary.path.split(separator: "/")
            let bucket = comps.count > 1 ? String(comps[0]) : "Root"
            var cur = byDir[bucket] ?? (0, 0)
            cur.add += file.summary.additions
            cur.del += file.summary.deletions
            byDir[bucket] = cur
        }
        return byDir.map { PullRequestChangeBreakdownItem(label: $0.key, additions: $0.value.add, deletions: $0.value.del) }
            .sorted { ($0.additions + $0.deletions) > ($1.additions + $1.deletions) }
    }

    public func loadPullRequestFilesViewed(target: GoatPullRequestTarget) async throws -> Set<String> {
        let envID = try prTargetEnv(target)
        let cwd = pullRequestCwd(environmentID: envID, projectID: target.projectId)
        let params = LiveGoatCoreClientProjections.encodeJSON([
            "cwd": cwd,
            "pullRequest": pullRequestWireTarget(target),
        ])
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "pull_request_viewed_files",
            paramsJSON: params,
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let container = (root["pullRequestViewedFiles"] as? [String: Any]) ?? root
        let paths = (container["paths"] as? [String]) ?? (container["viewedFiles"] as? [String]) ?? []
        return Set(paths)
    }

    public func setPullRequestFilesViewed(
        target: GoatPullRequestTarget,
        updates: [String: Bool]
    ) async throws -> Set<String> {
        let envID = try prTargetEnv(target)
        let cwd = pullRequestCwd(environmentID: envID, projectID: target.projectId)
        for (path, viewed) in updates {
            let params = LiveGoatCoreClientProjections.encodeJSON([
                "cwd": cwd,
                "pullRequest": pullRequestWireTarget(target),
                "input": ["path": path, "viewed": viewed],
            ])
            _ = try await performCanonicalRPC(
                environmentID: envID,
                method: "pull_request_set_file_viewed",
                paramsJSON: params,
                clientRequestID: UUID().uuidString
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
        let envID = try prTargetEnv(target)
        let cwd = pullRequestCwd(environmentID: envID, projectID: target.projectId)
        let params = LiveGoatCoreClientProjections.encodeJSON([
            "cwd": cwd,
            "pullRequest": pullRequestWireTarget(target),
        ])
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "pull_request_linked_threads",
            paramsJSON: params,
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let container = (root["pullRequestLinkedThreads"] as? [String: Any]) ?? root
        let arr = (container["threads"] as? [[String: Any]]) ?? []
        return arr.compactMap { row in
            guard let id = (row["threadId"] as? String) ?? (row["id"] as? String), !id.isEmpty else { return nil }
            return PullRequestLinkedThread(
                id: id,
                environmentId: envID,
                title: (row["title"] as? String) ?? "Thread",
                isSettled: (row["isSettled"] as? Bool) ?? (row["settled"] as? Bool) ?? false,
                isArchived: (row["isArchived"] as? Bool) ?? (row["archived"] as? Bool) ?? false
            )
        }
    }

    public func loadPullRequestReviewGuide(target: GoatPullRequestTarget) async throws -> PullRequestReviewGuideEnvelope {
        let detail = try await loadPullRequestDetailV2(target: target)
        return PullRequestReviewGuideEnvelope(
            enabled: detail.capabilities.reviewGuidesEnabled,
            canWrite: detail.capabilities.canWrite,
            currentHeadSha: detail.entry.headSha,
            guide: nil,
            runState: .idle
        )
    }

    public func generatePullRequestReviewGuide(target: GoatPullRequestTarget) async throws -> PullRequestReviewGuideEnvelope {
        try await loadPullRequestReviewGuide(target: target)
    }

    // MARK: - Pull Request Mutations

    public func runPullRequestAction(
        target: GoatPullRequestTarget,
        action: PullRequestMutationAction
    ) async throws -> PullRequestDetailRecord {
        let envID = try prTargetEnv(target)
        let cwd = pullRequestCwd(environmentID: envID, projectID: target.projectId)
        let input: [String: Any]
        switch action {
        case .merge(let method):
            input = ["action": "merge", "mergeMethod": method.rawValue.lowercased()]
        case .mergeStack(let stackNumber, let method, let expectedHeads):
            input = [
                "action": "merge_stack",
                "stackNumber": stackNumber,
                "mergeMethod": method.rawValue.lowercased(),
                "expectedHeads": expectedHeads.map { ["number": $0.number, "headSha": $0.headSha] },
            ]
        case .enableAutoMerge(let method):
            input = ["action": "enable_auto_merge", "mergeMethod": method.rawValue.lowercased()]
        case .disableAutoMerge:
            input = ["action": "disable_auto_merge"]
        case .close:
            input = ["action": "close"]
        case .reopen:
            input = ["action": "reopen"]
        case .ready:
            input = ["action": "ready_for_review"]
        case .draft:
            input = ["action": "convert_to_draft"]
        case .revert:
            input = ["action": "revert"]
        case .deleteBranch:
            input = ["action": "delete_branch"]
        case .approveWorkflows:
            input = ["action": "approve_workflows"]
        case .updateBranch(let method):
            input = ["action": "update_branch", "updateMethod": method]
        }
        let params = LiveGoatCoreClientProjections.encodeJSON([
            "cwd": cwd,
            "pullRequest": pullRequestWireTarget(target),
            "input": input,
        ])
        _ = try await performCanonicalRPC(
            environmentID: envID,
            method: "pull_request_run_action",
            paramsJSON: params,
            clientRequestID: UUID().uuidString
        )
        return try await loadPullRequestDetailV2(target: target)
    }

    public func updatePullRequest(
        target: GoatPullRequestTarget,
        update: PullRequestFieldUpdate
    ) async throws -> PullRequestDetailRecord {
        let envID = try prTargetEnv(target)
        let cwd = pullRequestCwd(environmentID: envID, projectID: target.projectId)
        var input: [String: Any] = [:]
        if let title = update.title { input["title"] = title }
        if let body = update.body { input["body"] = body }
        if let maintainer = update.maintainerCanModify { input["maintainerCanModify"] = maintainer }
        let params = LiveGoatCoreClientProjections.encodeJSON([
            "cwd": cwd,
            "pullRequest": pullRequestWireTarget(target),
            "input": input,
        ])
        _ = try await performCanonicalRPC(
            environmentID: envID,
            method: "pull_request_update",
            paramsJSON: params,
            clientRequestID: UUID().uuidString
        )
        return try await loadPullRequestDetailV2(target: target)
    }

    public func submitPullRequestReview(target: GoatPullRequestTarget, submission: PRReviewSubmission) async throws {
        let envID = try prTargetEnv(target)
        let cwd = pullRequestCwd(environmentID: envID, projectID: target.projectId)
        let commentsPayload: [[String: Any]] = submission.comments.map { comment in
            var dict: [String: Any] = [
                "path": comment.path,
                "body": comment.body,
                "line": comment.position.line,
                "side": comment.position.side.rawValue,
            ]
            if let oldPath = comment.oldPath { dict["oldPath"] = oldPath }
            return dict
        }
        let params = LiveGoatCoreClientProjections.encodeJSON([
            "cwd": cwd,
            "pullRequest": pullRequestWireTarget(target),
            "input": [
                "verdict": submission.verdict.rawValue,
                "body": submission.body,
                "comments": commentsPayload,
                "expectedHeadSha": submission.expectedHeadSHA,
            ] as [String: Any],
        ])
        _ = try await performCanonicalRPC(
            environmentID: envID,
            method: "pull_request_submit_review",
            paramsJSON: params,
            clientRequestID: UUID().uuidString
        )
    }

    public func postPullRequestComment(target: GoatPullRequestTarget, body: String) async throws {
        let envID = try prTargetEnv(target)
        let cwd = pullRequestCwd(environmentID: envID, projectID: target.projectId)
        let params = LiveGoatCoreClientProjections.encodeJSON([
            "cwd": cwd,
            "pullRequest": pullRequestWireTarget(target),
            "input": ["body": body],
        ])
        _ = try await performCanonicalRPC(
            environmentID: envID,
            method: "pull_request_comment",
            paramsJSON: params,
            clientRequestID: UUID().uuidString
        )
    }

    public func updatePullRequestComment(
        target: GoatPullRequestTarget,
        commentID: String,
        kind: PullRequestCommentKind,
        body: String
    ) async throws {
        let envID = try prTargetEnv(target)
        let cwd = pullRequestCwd(environmentID: envID, projectID: target.projectId)
        let params = LiveGoatCoreClientProjections.encodeJSON([
            "cwd": cwd,
            "pullRequest": pullRequestWireTarget(target),
            "input": [
                "commentId": commentID,
                "kind": kind.rawValue,
                "body": body,
            ],
        ])
        _ = try await performCanonicalRPC(
            environmentID: envID,
            method: "pull_request_update_comment",
            paramsJSON: params,
            clientRequestID: UUID().uuidString
        )
    }

    public func replyToPullRequestThread(
        target: GoatPullRequestTarget,
        threadID: String,
        body: String
    ) async throws -> ReviewThreadComment {
        let envID = try prTargetEnv(target)
        let cwd = pullRequestCwd(environmentID: envID, projectID: target.projectId)
        let params = LiveGoatCoreClientProjections.encodeJSON([
            "cwd": cwd,
            "pullRequest": pullRequestWireTarget(target),
            "input": ["threadId": threadID, "body": body],
        ])
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "pull_request_reply_thread",
            paramsJSON: params,
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let c = (root["comment"] as? [String: Any]) ?? root
        return ReviewThreadComment(
            id: (c["id"] as? String) ?? UUID().uuidString,
            authorLogin: ((c["author"] as? [String: Any])?["login"] as? String) ?? (c["authorLogin"] as? String),
            body: (c["body"] as? String) ?? body,
            createdAtMs: LiveGoatCoreClientProjections.uint64Value(c["createdAtMs"]) ?? UInt64(Date().timeIntervalSince1970 * 1000)
        )
    }

    public func setPullRequestThreadResolution(
        target: GoatPullRequestTarget,
        threadID: String,
        resolved: Bool
    ) async throws -> ReviewThread {
        let envID = try prTargetEnv(target)
        let cwd = pullRequestCwd(environmentID: envID, projectID: target.projectId)
        let params = LiveGoatCoreClientProjections.encodeJSON([
            "cwd": cwd,
            "pullRequest": pullRequestWireTarget(target),
            "input": ["threadId": threadID, "resolved": resolved],
        ])
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "pull_request_set_thread_resolution",
            paramsJSON: params,
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let t = (root["thread"] as? [String: Any]) ?? root
        return Self.parseReviewThread(t, fallbackID: threadID, fallbackResolved: resolved)
    }

    public func loadPullRequestThreadComments(
        target: GoatPullRequestTarget,
        threadID: String,
        cursor: String
    ) async throws -> PullRequestThreadCommentsPage {
        _ = cursor
        let activity = try await loadPullRequestActivity(target: target)
        if let disc = activity.discussions.first(where: { $0.id == threadID }) {
            return PullRequestThreadCommentsPage(
                comments: disc.thread.comments,
                metadataByID: disc.commentMetadataByID,
                nextCursor: nil
            )
        }
        return PullRequestThreadCommentsPage(comments: [])
    }

    public func setPullRequestReaction(
        target: GoatPullRequestTarget,
        subjectID: String?,
        content: PullRequestReactionKind,
        reacted: Bool
    ) async throws {
        let envID = try prTargetEnv(target)
        let cwd = pullRequestCwd(environmentID: envID, projectID: target.projectId)
        var input: [String: Any] = [
            "content": content.rawValue,
            "reacted": reacted,
        ]
        if let subjectID, !subjectID.isEmpty { input["subjectId"] = subjectID }
        let params = LiveGoatCoreClientProjections.encodeJSON([
            "cwd": cwd,
            "pullRequest": pullRequestWireTarget(target),
            "input": input,
        ])
        _ = try await performCanonicalRPC(
            environmentID: envID,
            method: "pull_request_set_reaction",
            paramsJSON: params,
            clientRequestID: UUID().uuidString
        )
    }

    public func loadPullRequestLabelCandidates(target: GoatPullRequestTarget) async throws -> PullRequestLabelCandidatesResult {
        let envID = try prTargetEnv(target)
        let cwd = pullRequestCwd(environmentID: envID, projectID: target.projectId)
        let params = LiveGoatCoreClientProjections.encodeJSON([
            "cwd": cwd,
            "pullRequest": pullRequestWireTarget(target),
            "input": [:] as [String: Any],
        ])
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "pull_request_label_candidates",
            paramsJSON: params,
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let container = (root["pullRequestLabelCandidates"] as? [String: Any]) ?? root
        let arr = (container["labels"] as? [[String: Any]]) ?? []
        let labels: [PullRequestLabelItem] = arr.compactMap { row in
            guard let name = row["name"] as? String, !name.isEmpty else { return nil }
            return PullRequestLabelItem(
                name: name,
                color: row["color"] as? String,
                description: row["description"] as? String,
                isApplied: (row["isApplied"] as? Bool) ?? false
            )
        }
        return PullRequestLabelCandidatesResult(labels: labels, truncated: (container["truncated"] as? Bool) ?? false)
    }

    public func setPullRequestLabels(
        target: GoatPullRequestTarget,
        labels: [String],
        applied: Bool
    ) async throws -> [PullRequestLabelItem] {
        let envID = try prTargetEnv(target)
        let cwd = pullRequestCwd(environmentID: envID, projectID: target.projectId)
        let params = LiveGoatCoreClientProjections.encodeJSON([
            "cwd": cwd,
            "pullRequest": pullRequestWireTarget(target),
            "input": ["labels": labels, "applied": applied],
        ])
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "pull_request_set_labels",
            paramsJSON: params,
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let arr = (root["labels"] as? [[String: Any]]) ?? []
        if !arr.isEmpty {
            return arr.compactMap { row in
                guard let name = row["name"] as? String else { return nil }
                return PullRequestLabelItem(name: name, color: row["color"] as? String, isApplied: true)
            }
        }
        return applied ? labels.map { PullRequestLabelItem(name: $0, isApplied: true) } : []
    }

    public func loadPullRequestReviewerCandidates(
        target: GoatPullRequestTarget,
        query: String?
    ) async throws -> PullRequestReviewerCandidatesResult {
        let envID = try prTargetEnv(target)
        let cwd = pullRequestCwd(environmentID: envID, projectID: target.projectId)
        var input: [String: Any] = [:]
        if let query, !query.isEmpty { input["query"] = query }
        let params = LiveGoatCoreClientProjections.encodeJSON([
            "cwd": cwd,
            "pullRequest": pullRequestWireTarget(target),
            "input": input,
        ])
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "pull_request_reviewer_candidates",
            paramsJSON: params,
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let container = (root["pullRequestReviewerCandidates"] as? [String: Any]) ?? root
        let arr = (container["reviewers"] as? [[String: Any]]) ?? (container["candidates"] as? [[String: Any]]) ?? []
        let reviewers: [PullRequestReviewerEntry] = arr.compactMap { row in
            guard let login = (row["login"] as? String) ?? (row["id"] as? String), !login.isEmpty else { return nil }
            return PullRequestReviewerEntry(
                id: (row["id"] as? String) ?? login,
                login: login,
                name: row["name"] as? String,
                avatarUrl: row["avatarUrl"] as? String,
                isTeam: (row["isTeam"] as? Bool) ?? false,
                reviewState: row["reviewState"] as? String,
                isOutdated: (row["isOutdated"] as? Bool) ?? false,
                isRequested: (row["isRequested"] as? Bool) ?? false
            )
        }
        return PullRequestReviewerCandidatesResult(reviewers: reviewers, truncated: (container["truncated"] as? Bool) ?? false)
    }

    public func requestPullRequestReviewers(
        target: GoatPullRequestTarget,
        reviewers: [PullRequestReviewerInput],
        requested: Bool
    ) async throws {
        let envID = try prTargetEnv(target)
        let cwd = pullRequestCwd(environmentID: envID, projectID: target.projectId)
        let params = LiveGoatCoreClientProjections.encodeJSON([
            "cwd": cwd,
            "pullRequest": pullRequestWireTarget(target),
            "input": [
                "reviewers": reviewers.map { ["id": $0.id, "isTeam": $0.isTeam] },
                "requested": requested,
            ] as [String: Any],
        ])
        _ = try await performCanonicalRPC(
            environmentID: envID,
            method: "pull_request_request_reviewers",
            paramsJSON: params,
            clientRequestID: UUID().uuidString
        )
    }

    // MARK: - Thread Linked Pull Requests V2

    public func loadThreadLinkedPullRequests(thread: GoatThreadRef) async throws -> [ThreadLinkedPullRequestRecord] {
        let (envID, rawThreadID, _) = try resolveGitThreadContext(thread)
        let params = LiveGoatCoreClientProjections.encodeJSON(["threadId": rawThreadID])
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "thread_pull_request",
            paramsJSON: params,
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        return Self.parseThreadLinkedPullRequests(root, environmentID: envID, projectID: frames.threadCardMetadata(environmentID: envID, rawThreadID: rawThreadID)?.projectID ?? "")
    }

    public func linkThreadPullRequest(thread: GoatThreadRef, input: String) async throws -> [ThreadLinkedPullRequestRecord] {
        _ = try await linkThreadPullRequest(thread: thread, reference: input)
        return try await loadThreadLinkedPullRequests(thread: thread)
    }

    public func unlinkThreadPullRequest(
        thread: GoatThreadRef,
        pullRequestURL: String
    ) async throws -> [ThreadLinkedPullRequestRecord] {
        _ = try await unlinkThreadPullRequest(thread: thread, url: pullRequestURL)
        return try await loadThreadLinkedPullRequests(thread: thread)
    }

    public func setThreadPullRequestWatch(
        thread: GoatThreadRef,
        pullRequestURL: String,
        watching: Bool
    ) async throws -> [ThreadLinkedPullRequestRecord] {
        _ = try await setThreadPullRequestWatch(thread: thread, url: pullRequestURL, watching: watching)
        return try await loadThreadLinkedPullRequests(thread: thread)
    }
}

// MARK: - PullRequestRoutingVerifying

extension LiveGoatCoreClient: PullRequestRoutingVerifying {
    public var supportsPullRequestRoutingVerification: Bool { true }

    public func loadPullRequestRoutingOrigin(target: GoatPullRequestTarget) async throws -> PullRequestRoutingOriginIdentity? {
        let envID = try resolveEnvironmentID(explicit: target.environmentId.isEmpty ? nil : target.environmentId)
        let cwd = pullRequestCwd(environmentID: envID, projectID: target.projectId)
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "forge_providers",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["cwd": cwd]),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let providers = ((root["forgeProviders"] as? [String: Any])?["providers"] as? [[String: Any]])
            ?? (root["providers"] as? [[String: Any]])
            ?? []
        let targetHost = (target.host ?? "github.com").lowercased()
        let matched = providers.first { (($0["host"] as? String) ?? "github.com").lowercased() == targetHost } ?? providers.first
        guard let matched,
              let accountID = (matched["accountId"] as? String) ?? (matched["login"] as? String),
              !accountID.isEmpty else {
            return nil
        }
        let proj = frames.catalog.liveProjects(environmentID: envID).first(where: { $0.id == target.projectId })
        return PullRequestRoutingOriginIdentity(
            provider: (matched["provider"] as? String) ?? "github",
            host: (matched["host"] as? String) ?? targetHost,
            accountId: accountID,
            projectTitle: proj?.title,
            workspaceRoot: proj?.workspaceRoot
        )
    }

    public func loadPullRequestRoutingIdentity(environmentID: String, host: String) async throws -> PullRequestRoutingAccountIdentity? {
        let envID = try resolveEnvironmentID(explicit: environmentID)
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "forge_providers",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON([:]),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let providers = ((root["forgeProviders"] as? [String: Any])?["providers"] as? [[String: Any]])
            ?? (root["providers"] as? [[String: Any]])
            ?? []
        let targetHost = host.lowercased()
        let matched = providers.first { (($0["host"] as? String) ?? "github.com").lowercased() == targetHost }
        guard let matched,
              let accountID = (matched["accountId"] as? String) ?? (matched["login"] as? String),
              !accountID.isEmpty else {
            return nil
        }
        return PullRequestRoutingAccountIdentity(
            provider: (matched["provider"] as? String) ?? "github",
            host: (matched["host"] as? String) ?? host,
            accountId: accountID
        )
    }

    public func reportPullRequestRoutedState(target: GoatPullRequestTarget, state: PrState, isDraft: Bool) async {
        _ = (target, state, isDraft)
    }
}
