import Foundation

/// Pull Request mutations, thread-linked PR operations, check logs, routing verification,
/// and collapsed `GoatCoreClientForwarding` conformances (`MIG-04`).
extension LiveGoatCoreClient {
    // MARK: - Pull Request Mutations

    public func runPullRequestAction(
        target: GoatPullRequestTarget,
        action: PullRequestMutationAction
    ) async throws -> PullRequestDetailRecord {
        let (panel, cwd, rawThreadID) = try prTargetContext(target)
        var input: [String: Any]
        switch action {
        case .merge(let method, let headSha):
            input = ["action": "merge", "mergeMethod": Self.wireMergeMethod(method)]
            if let head = headSha?.trimmingCharacters(in: .whitespacesAndNewlines), !head.isEmpty {
                if await hostChecksHead(of: target, method: method) {
                    input["headSha"] = head
                } else if try await loadPullRequestDetailV2(target: target, refresh: true).entry.headSha != head {
                    throw GoatCoreError.rpcFailure(message: ForgeText.headChanged.string())
                }
            }
        case .mergeStack:
            throw GoatCoreError.rpcFailure(message: "Stack merge is not supported over mobile WebSocket.")
        case .enableAutoMerge(let method):
            input = ["action": "enable-auto-merge", "mergeMethod": Self.wireMergeMethod(method)]
        case .disableAutoMerge:
            input = ["action": "disable-auto-merge"]
        case .close:
            input = ["action": "close"]
        case .reopen:
            input = ["action": "reopen"]
        case .ready:
            input = ["action": "ready"]
        case .draft:
            input = ["action": "draft"]
        case .revert:
            input = ["action": "revert"]
        case .deleteBranch:
            input = ["action": "delete-branch"]
        case .approveWorkflows:
            input = ["action": "approve-workflows"]
        case .updateBranch(let method):
            input = ["action": "update-branch", "updateMethod": method.lowercased()]
        }
        _ = try await performPullRequestRPC(
            panel: panel,
            method: "pull_request_run_action",
            payload: ["cwd": cwd, "pullRequest": pullRequestWireTarget(target), "input": input],
            threadID: rawThreadID
        )
        return try await loadPullRequestDetailV2(target: target, refresh: true)
    }

    /// Whether the host compares the commit itself. It refuses a merge that names a commit where its forge cannot
    /// (pr_writes_authorization.rs). Without an answer the commit is sent, so nothing unseen gets merged.
    private func hostChecksHead(of target: GoatPullRequestTarget, method: PrMergeMethod) async -> Bool {
        guard let (panel, cwd, rawThreadID) = try? prTargetContext(target),
              let raw = try? await performPullRequestRPC(
                  panel: panel, method: "pull_request_capabilities",
                  payload: ["cwd": cwd, "pullRequest": pullRequestWireTarget(target)], threadID: rawThreadID
              ),
              let root = LiveGoatCoreClientProjections.parseJSONObject(raw),
              let capabilities = (root["pullRequestCapabilities"] as? [String: Any] ?? root)["capabilities"] as? [String: Any]
        else { return true }
        return (capabilities["expectedHeadMergeMethods"] as? [String])?.contains(Self.wireMergeMethod(method)) ?? false
    }

    public func updatePullRequest(
        target: GoatPullRequestTarget,
        update: PullRequestFieldUpdate
    ) async throws -> PullRequestDetailRecord {
        let (panel, cwd, rawThreadID) = try prTargetContext(target)
        var input: [String: Any] = [:]
        if let title = update.title { input["title"] = title }
        if let body = update.body { input["body"] = body }
        if let maintainer = update.maintainerCanModify { input["maintainerCanModify"] = maintainer }
        _ = try await performPullRequestRPC(
            panel: panel,
            method: "pull_request_update",
            payload: ["cwd": cwd, "pullRequest": pullRequestWireTarget(target), "input": input],
            threadID: rawThreadID
        )
        return try await loadPullRequestDetailV2(target: target, refresh: true)
    }

    public func submitPullRequestReview(target: GoatPullRequestTarget, submission: PRReviewSubmission) async throws {
        let (panel, cwd, rawThreadID) = try prTargetContext(target)
        let commentsPayload: [[String: Any]] = submission.comments.map { comment in
            var dict: [String: Any] = [
                "path": comment.path,
                "body": comment.body,
                "position": Self.wireReviewPosition(comment.position),
            ]
            if let oldPath = comment.oldPath, !oldPath.isEmpty { dict["oldPath"] = oldPath }
            return dict
        }
        _ = try await performPullRequestRPC(
            panel: panel,
            method: "pull_request_submit_review",
            payload: [
                "cwd": cwd,
                "pullRequest": pullRequestWireTarget(target),
                "input": [
                    "verdict": submission.verdict.rawValue,
                    "body": submission.body,
                    "comments": commentsPayload,
                    "expectedHeadSha": submission.expectedHeadSHA,
                ] as [String: Any],
            ],
            threadID: rawThreadID
        )
    }

    public func postPullRequestComment(target: GoatPullRequestTarget, body: String) async throws {
        let (panel, cwd, rawThreadID) = try prTargetContext(target)
        _ = try await performPullRequestRPC(
            panel: panel,
            method: "pull_request_comment",
            payload: ["cwd": cwd, "pullRequest": pullRequestWireTarget(target), "input": ["body": body]],
            threadID: rawThreadID
        )
    }

    public func updatePullRequestComment(
        target: GoatPullRequestTarget,
        commentID: String,
        kind: PullRequestCommentKind,
        body: String
    ) async throws {
        guard kind == .issueComment || kind == .reviewComment else {
            throw GoatCoreError.rpcFailure(message: "Editing review summaries is not supported by the forge wire contract.")
        }
        let (panel, cwd, rawThreadID) = try prTargetContext(target)
        _ = try await performPullRequestRPC(
            panel: panel,
            method: "pull_request_update_comment",
            payload: [
                "cwd": cwd,
                "pullRequest": pullRequestWireTarget(target),
                "input": ["commentId": commentID, "kind": kind.rawValue, "body": body],
            ],
            threadID: rawThreadID
        )
    }

    public func replyToPullRequestThread(
        target: GoatPullRequestTarget,
        threadID: String,
        body: String
    ) async throws -> ReviewThreadComment {
        let (panel, cwd, rawThreadID) = try prTargetContext(target)
        let raw = try await performPullRequestRPC(
            panel: panel,
            method: "pull_request_reply_thread",
            payload: [
                "cwd": cwd,
                "pullRequest": pullRequestWireTarget(target),
                "input": ["threadId": threadID, "body": body],
            ],
            threadID: rawThreadID
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let c = (root["comment"] as? [String: Any]) ?? root
        if let realID = (c["id"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !realID.isEmpty {
            return ReviewThreadComment(
                id: realID,
                authorLogin: ((c["author"] as? [String: Any])?["login"] as? String) ?? (c["authorLogin"] as? String),
                body: (c["body"] as? String) ?? body,
                createdAtMs: LiveGoatCoreClientProjections.uint64Value(c["createdAtMs"]) ?? UInt64(Date().timeIntervalSince1970 * 1000)
            )
        }
        let activity = try await loadPullRequestActivity(target: target)
        if let thread = activity.discussions.first(where: { $0.id == threadID })?.thread {
            let trimmedBody = body.trimmingCharacters(in: .whitespacesAndNewlines)
            if let exact = thread.comments.last(where: { $0.body.trimmingCharacters(in: .whitespacesAndNewlines) == trimmedBody }) {
                return exact
            }
            if let latest = thread.comments.last { return latest }
        }
        throw GoatCoreError.rpcFailure(message: "Reply was posted, but the updated discussion could not be reloaded.")
    }

    public func setPullRequestThreadResolution(
        target: GoatPullRequestTarget,
        threadID: String,
        resolved: Bool
    ) async throws -> ReviewThread {
        let (panel, cwd, rawThreadID) = try prTargetContext(target)
        let raw = try await performPullRequestRPC(
            panel: panel,
            method: "pull_request_set_thread_resolution",
            payload: [
                "cwd": cwd,
                "pullRequest": pullRequestWireTarget(target),
                "input": ["threadId": threadID, "resolved": resolved],
            ],
            threadID: rawThreadID
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        if let threadObj = root["thread"] as? [String: Any] {
            return Self.parseReviewThread(threadObj, fallbackID: threadID, fallbackResolved: resolved)
        }
        if root["comments"] != nil {
            return Self.parseReviewThread(root, fallbackID: threadID, fallbackResolved: resolved)
        }
        if let activity = try? await loadPullRequestActivity(target: target),
           let fresh = activity.discussions.first(where: { $0.id == threadID })?.thread {
            return ReviewThread(
                id: fresh.id, path: fresh.path, line: fresh.line, side: fresh.side,
                isResolved: resolved, isOutdated: fresh.isOutdated,
                comments: fresh.comments, commentCount: fresh.commentCount
            )
        }
        return Self.parseReviewThread(root, fallbackID: threadID, fallbackResolved: resolved)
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
        let (panel, cwd, rawThreadID) = try prTargetContext(target)
        var input: [String: Any] = ["content": content.rawValue, "reacted": reacted]
        if let subjectID, !subjectID.isEmpty { input["subjectId"] = subjectID }
        _ = try await performPullRequestRPC(
            panel: panel,
            method: "pull_request_set_reaction",
            payload: ["cwd": cwd, "pullRequest": pullRequestWireTarget(target), "input": input],
            threadID: rawThreadID
        )
    }

    public func loadPullRequestLabelCandidates(target: GoatPullRequestTarget) async throws -> PullRequestLabelCandidatesResult {
        let (panel, cwd, rawThreadID) = try prTargetContext(target)
        let raw = try await performPullRequestRPC(
            panel: panel,
            method: "pull_request_label_candidates",
            payload: ["cwd": cwd, "pullRequest": pullRequestWireTarget(target), "input": [:] as [String: Any]],
            threadID: rawThreadID
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let container = (root["pullRequestLabelCandidates"] as? [String: Any]) ?? root
        let arr = (container["candidates"] as? [[String: Any]]) ?? (container["labels"] as? [[String: Any]]) ?? []
        let labels = Self.parsePullRequestLabels(arr, defaultApplied: false)
        return PullRequestLabelCandidatesResult(labels: labels, truncated: (container["truncated"] as? Bool) ?? false)
    }

    public func setPullRequestLabels(
        target: GoatPullRequestTarget,
        labels: [String],
        applied: Bool
    ) async throws -> [PullRequestLabelItem] {
        let (panel, cwd, rawThreadID) = try prTargetContext(target)
        let raw = try await performPullRequestRPC(
            panel: panel,
            method: "pull_request_set_labels",
            payload: [
                "cwd": cwd,
                "pullRequest": pullRequestWireTarget(target),
                "input": ["labels": labels, "applied": applied],
            ],
            threadID: rawThreadID
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        if let arr = root["labels"] as? [[String: Any]] {
            return Self.parsePullRequestLabels(arr, defaultApplied: true)
        }
        let refreshRaw = try await performPullRequestRPC(
            panel: panel,
            method: "pull_request_get",
            payload: [
                "cwd": cwd,
                "pullRequest": pullRequestWireTarget(target),
                "includeDetail": true,
                "refresh": true,
            ],
            threadID: rawThreadID
        )
        let refreshRoot = LiveGoatCoreClientProjections.parseJSONObject(refreshRaw) ?? [:]
        let detailObj = (refreshRoot["pullRequestDetail"] as? [String: Any]) ?? (refreshRoot["pullRequest"] as? [String: Any])
        let summaryObj = (detailObj?["summary"] as? [String: Any]) ?? detailObj
        if summaryObj?["labels"] is [[String: Any]] {
            return Self.parsePullRequestDetailRecord(
                refreshRoot,
                target: target,
                environmentLabel: resolvedEnvironmentLabel(for: panel)
            ).entry.labels
        }
        return try await loadPullRequestLabelCandidates(target: target).labels.filter(\.isApplied)
    }

    public func loadPullRequestReviewerCandidates(
        target: GoatPullRequestTarget,
        query: String?
    ) async throws -> PullRequestReviewerCandidatesResult {
        let (panel, cwd, rawThreadID) = try prTargetContext(target)
        var input: [String: Any] = [:]
        if let query, !query.isEmpty { input["query"] = query }
        let raw = try await performPullRequestRPC(
            panel: panel,
            method: "pull_request_reviewer_candidates",
            payload: ["cwd": cwd, "pullRequest": pullRequestWireTarget(target), "input": input],
            threadID: rawThreadID
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let container = (root["pullRequestReviewerCandidates"] as? [String: Any]) ?? root
        let arr = (container["reviewers"] as? [[String: Any]]) ?? (container["candidates"] as? [[String: Any]]) ?? []
        let reviewers = Self.parsePullRequestReviewers(arr)
        return PullRequestReviewerCandidatesResult(reviewers: reviewers, truncated: (container["truncated"] as? Bool) ?? false)
    }

    public func requestPullRequestReviewers(
        target: GoatPullRequestTarget,
        reviewers: [PullRequestReviewerInput],
        requested: Bool
    ) async throws {
        let (panel, cwd, rawThreadID) = try prTargetContext(target)
        _ = try await performPullRequestRPC(
            panel: panel,
            method: "pull_request_request_reviewers",
            payload: [
                "cwd": cwd,
                "pullRequest": pullRequestWireTarget(target),
                "input": [
                    "reviewers": reviewers.map { ["id": $0.id, "kind": $0.isTeam ? "team" : "user"] },
                    "requested": requested,
                ] as [String: Any],
            ],
            threadID: rawThreadID
        )
    }

    // MARK: - Thread Linked Pull Requests V2

    public func loadThreadLinkedPullRequests(thread: GoatThreadRef) async throws -> [ThreadLinkedPullRequestRecord] {
        let ctx = try resolveGitThreadContext(thread)
        var payload: [String: Any] = ["threadId": ctx.rawThreadID]
        if let remoteMachine = ctx.remoteMachine { payload["machine"] = remoteMachine.wireObject }
        let raw = try await performCanonicalRPC(
            environmentID: ctx.transportEnvID,
            method: "thread_pull_request",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        return Self.parseThreadLinkedPullRequests(
            root,
            environmentID: ctx.logicalEnvID,
            projectID: frames.threadCardMetadata(environmentID: ctx.logicalEnvID, rawThreadID: ctx.rawThreadID)?.projectID ?? "",
            canWatch: frames.botSettings.snapshot(for: ctx.transportEnvID).scopes?.contains("orchestration:operate") ?? false
        )
    }

    public func linkThreadPullRequest(thread: GoatThreadRef, input: String) async throws -> [ThreadLinkedPullRequestRecord] {
        _ = try await linkThreadPullRequest(thread: thread, reference: input)
        return try await loadThreadLinkedPullRequests(thread: thread)
    }

    public func unlinkThreadPullRequest(thread: GoatThreadRef, pullRequestURL: String) async throws -> [ThreadLinkedPullRequestRecord] {
        _ = try await unlinkThreadPullRequest(thread: thread, url: pullRequestURL)
        return try await loadThreadLinkedPullRequests(thread: thread)
    }

    public func setThreadPullRequestWatch(thread: GoatThreadRef, pullRequestURL: String, watching: Bool) async throws -> [ThreadLinkedPullRequestRecord] {
        _ = try await setThreadPullRequestWatch(thread: thread, url: pullRequestURL, watching: watching)
        return try await loadThreadLinkedPullRequests(thread: thread)
    }
}

// MARK: - PullRequestCheckLogLoading, PullRequestRoutingVerifying & PAR-13 Diff Contents

extension LiveGoatCoreClient: PullRequestCheckLogLoading {
    public func loadPullRequestCheckLog(
        target: GoatPullRequestTarget,
        checkURL: String
    ) async throws -> PullRequestCheckLogResult {
        let trimmedURL = checkURL.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedURL.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Check run has no log URL.")
        }
        let (panel, cwd, rawThreadID) = try prTargetContext(target)
        let raw = try await performPullRequestRPC(
            panel: panel,
            method: "pull_request_check_log",
            payload: ["cwd": cwd, "pullRequest": pullRequestWireTarget(target), "checkUrl": trimmedURL],
            threadID: rawThreadID
        )
        return Self.parsePullRequestCheckLog(LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:])
    }
}

extension PullRequestRoutingClient: PullRequestCheckLogLoading {
    public func loadPullRequestCheckLog(
        target: GoatPullRequestTarget,
        checkURL: String
    ) async throws -> PullRequestCheckLogResult {
        guard let loader = underlying as? any PullRequestCheckLogLoading else {
            throw GoatCoreError.coreBindingNotAttached(operation: "pullRequests.checkLog(#\(target.number))")
        }
        return try await executeRoutedRead(target: target) { dispatched in
            try await loader.loadPullRequestCheckLog(target: dispatched, checkURL: checkURL)
        }.result
    }
}

extension LiveGoatCoreClient: PullRequestRoutingVerifying {
    public var supportsPullRequestRoutingVerification: Bool { true }

    public func loadPullRequestRoutingOrigin(target: GoatPullRequestTarget) async throws -> PullRequestRoutingOriginIdentity? {
        let panel = try resolvePanelTransport(for: target.environmentId.isEmpty ? nil : target.environmentId)
        let rawThreadID: String? = target.threadId
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .flatMap { $0.isEmpty ? nil : HostScopedThreadID.rawThreadID(from: $0) }
        if panel.remoteMachine != nil, rawThreadID == nil { return nil }
        var payload: [String: Any] = [:]
        if let cwd = pullRequestProjectTargets(environmentID: panel.logicalEnvironmentID, projectID: target.projectId).first?.cwd {
            payload["cwd"] = cwd
        }
        let raw = try await performPullRequestRPC(panel: panel, method: "forge_providers", payload: payload, threadID: rawThreadID)
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        guard let matched = Self.extractForgeProviderAccount(
            from: root,
            targetHost: (target.host ?? "github.com").lowercased(),
            allowFallbackFirst: true
        ) else { return nil }
        let proj = frames.catalog.liveProjects(environmentID: panel.logicalEnvironmentID).first { $0.id == target.projectId }
        return PullRequestRoutingOriginIdentity(
            provider: matched.provider, host: matched.host, accountId: matched.accountID,
            projectTitle: proj?.title, workspaceRoot: proj?.workspaceRoot
        )
    }

    public func loadPullRequestRoutingIdentity(environmentID: String, host: String) async throws -> PullRequestRoutingAccountIdentity? {
        let panel = try resolvePanelTransport(for: environmentID)
        if panel.remoteMachine != nil { return nil }
        let raw = try await performPullRequestRPC(panel: panel, method: "forge_providers", payload: [:])
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        guard let matched = Self.extractForgeProviderAccount(
            from: root,
            targetHost: host.lowercased(),
            allowFallbackFirst: false
        ) else { return nil }
        return PullRequestRoutingAccountIdentity(provider: matched.provider, host: matched.host, accountId: matched.accountID)
    }

    private static func extractForgeProviderAccount(
        from root: [String: Any],
        targetHost: String,
        allowFallbackFirst: Bool
    ) -> (provider: String, host: String, accountID: String)? {
        let providers: [[String: Any]] = (root["forgeProviders"] as? [[String: Any]])
            ?? ((root["forgeProviders"] as? [String: Any])?["providers"] as? [[String: Any]])
            ?? (root["providers"] as? [[String: Any]])
            ?? []
        var candidates: [(provider: String, host: String, accountID: String, active: Bool)] = []
        for entry in providers {
            let kind = (entry["kind"] as? String) ?? (entry["provider"] as? String) ?? "github"
            if let auth = entry["auth"] as? [String: Any] {
                if let accounts = auth["accounts"] as? [[String: Any]], !accounts.isEmpty {
                    for acct in accounts {
                        guard (acct["authenticated"] as? Bool) ?? true,
                              let accountID = acct["account"] as? String, !accountID.isEmpty else { continue }
                        let host = (acct["host"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? "github.com"
                        candidates.append((kind, host, accountID, (acct["active"] as? Bool) ?? false))
                    }
                } else if let accountID = auth["account"] as? String, !accountID.isEmpty {
                    let status = ((auth["status"] as? String) ?? "").lowercased()
                    if status.isEmpty || status == "authenticated" {
                        let host = (auth["host"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? "github.com"
                        candidates.append((kind, host, accountID, true))
                    }
                }
            } else if let accountID = (entry["accountId"] as? String) ?? (entry["login"] as? String), !accountID.isEmpty {
                let host = (entry["host"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? "github.com"
                candidates.append((kind, host, accountID, true))
            }
        }
        if let exactActive = candidates.first(where: { $0.host.lowercased() == targetHost && $0.active }) {
            return (exactActive.provider, exactActive.host, exactActive.accountID)
        }
        if let exact = candidates.first(where: { $0.host.lowercased() == targetHost }) {
            return (exact.provider, exact.host, exact.accountID)
        }
        if allowFallbackFirst, let first = candidates.first {
            return (first.provider, first.host, first.accountID)
        }
        return nil
    }

    public func reportPullRequestRoutedState(target: GoatPullRequestTarget, state: PrState, isDraft: Bool) async {
        _ = (target, state, isDraft)
    }

    public func loadPullRequestDiffFileContents(
        target: GoatPullRequestTarget,
        commit: String? = nil,
        changeType: PullRequestDiffChangeType,
        oldPath: String,
        newPath: String
    ) async throws -> PullRequestDiffFileContentsSnapshot {
        let trimmedOld = oldPath.trimmingCharacters(in: .whitespacesAndNewlines)
        let trimmedNew = newPath.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedOld.isEmpty, !trimmedNew.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "pull_request_diff_file_contents requires non-empty oldPath and newPath.")
        }
        let ctx = try prTargetContext(target)
        var payload: [String: Any] = [
            "cwd": ctx.cwd,
            "pullRequest": pullRequestWireTarget(target),
            "changeType": changeType.rawValue,
            "oldPath": trimmedOld,
            "newPath": trimmedNew,
        ]
        if let commit = commit?.trimmingCharacters(in: .whitespacesAndNewlines), !commit.isEmpty {
            payload["commit"] = commit
        }
        let raw = try await performPullRequestRPC(
            panel: ctx.panel,
            method: "pull_request_diff_file_contents",
            payload: payload,
            threadID: ctx.rawThreadID
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let contentsObj = (root["pullRequestDiffFileContents"] as? [String: Any]) ?? root
        return PullRequestDiffFileContentsSnapshot(
            oldContents: (contentsObj["oldContents"] as? String) ?? "",
            newContents: (contentsObj["newContents"] as? String) ?? ""
        )
    }
}

extension LiveGoatCoreClient: GoatGitAndWorkspaceOpsClientProtocol, PullRequestStackMergeCapabilityProviding {
    public var supportsPullRequestStackMerge: Bool { false }
}

extension PullRequestRoutingClient: PullRequestStackMergeCapabilityProviding {
    public var supportsPullRequestStackMerge: Bool {
        (underlying as? any PullRequestStackMergeCapabilityProviding)?.supportsPullRequestStackMerge ?? true
    }
}

extension GoatCoreClientForwarding {
    public var supportsPullRequestStackMerge: Bool {
        guard let ready = readyForwardingTarget else { return false }
        return (ready as? any PullRequestStackMergeCapabilityProviding)?.supportsPullRequestStackMerge ?? true
    }
}

// MARK: - Collapsed Forwarding Conformances (shared by CutoverGated & DeferredLive)

extension GoatCoreClientForwarding {
    private func forwardGitWorkspaceOps(_ operation: String, methodName: String) async throws -> any GoatGitAndWorkspaceOpsClientProtocol {
        guard let ops = try await forwardingTarget(operation: operation) as? any GoatGitAndWorkspaceOpsClientProtocol else {
            throw GoatCoreError.coreBindingNotAttached(operation: methodName)
        }
        return ops
    }

    public func loadPullRequestCheckLog(target: GoatPullRequestTarget, checkURL: String) async throws -> PullRequestCheckLogResult {
        guard let loader = try await forwardingTarget(operation: "loading pull request check log") as? any PullRequestCheckLogLoading else {
            throw GoatCoreError.coreBindingNotAttached(operation: "pullRequests.checkLog(#\(target.number))")
        }
        return try await loader.loadPullRequestCheckLog(target: target, checkURL: checkURL)
    }

    public func loadVcsCommits(threadID: String, runID: String?) async throws -> LocalGitCommitListSnapshot {
        try await forwardGitWorkspaceOps("loading git commits", methodName: "loadVcsCommits")
            .loadVcsCommits(threadID: threadID, runID: runID)
    }

    public func writeWorkspaceFile(
        environmentID: String?, cwd: String, threadID: String, relativePath: String,
        contents: String, expectedVersion: String?, textFormat: WorkspaceFileTextFormat?
    ) async throws -> WorkspaceFileWrittenResult {
        try await forwardGitWorkspaceOps("writing workspace file", methodName: "writeWorkspaceFile")
            .writeWorkspaceFile(environmentID: environmentID, cwd: cwd, threadID: threadID, relativePath: relativePath, contents: contents, expectedVersion: expectedVersion, textFormat: textFormat)
    }

    public func deleteGitBranch(
        environmentID: String?, cwd: String, branch: String, force: Bool?, threadID: String?
    ) async throws -> GitDeleteBranchOutcome {
        try await forwardGitWorkspaceOps("deleting git branch", methodName: "deleteGitBranch")
            .deleteGitBranch(environmentID: environmentID, cwd: cwd, branch: branch, force: force, threadID: threadID)
    }

    public func preparePullRequestThread(
        environmentID: String?, cwd: String, reference: String, mode: GitPreparePullRequestMode, threadID: String?
    ) async throws -> GitPreparePullRequestThreadOutcome {
        try await forwardGitWorkspaceOps("preparing pull request thread", methodName: "preparePullRequestThread")
            .preparePullRequestThread(environmentID: environmentID, cwd: cwd, reference: reference, mode: mode, threadID: threadID)
    }

    public func loadPullRequestDiffFileContents(
        target: GoatPullRequestTarget, commit: String?, changeType: PullRequestDiffChangeType, oldPath: String, newPath: String
    ) async throws -> PullRequestDiffFileContentsSnapshot {
        try await forwardGitWorkspaceOps("loading pull request diff file contents", methodName: "loadPullRequestDiffFileContents")
            .loadPullRequestDiffFileContents(target: target, commit: commit, changeType: changeType, oldPath: oldPath, newPath: newPath)
    }

    public func refreshVcsUpstream(
        environmentID: String?, cwd: String, threadID: String?, includePR: Bool?, includeBranchChanges: Bool?
    ) async throws -> ThreadGitStatusSummary {
        try await forwardGitWorkspaceOps("refreshing git upstream", methodName: "refreshVcsUpstream")
            .refreshVcsUpstream(environmentID: environmentID, cwd: cwd, threadID: threadID, includePR: includePR, includeBranchChanges: includeBranchChanges)
    }

    public func loadWorkspaceGitStatus(
        environmentID: String?, cwd: String, threadID: String?
    ) async throws -> WorkspaceGitStatusSnapshot {
        try await forwardGitWorkspaceOps("loading workspace git status", methodName: "loadWorkspaceGitStatus")
            .loadWorkspaceGitStatus(environmentID: environmentID, cwd: cwd, threadID: threadID)
    }

    public func searchWorkspaceContents(
        environmentID: String?, cwd: String, query: String, limit: Int,
        caseSensitive: Bool, wholeWord: Bool, useRegex: Bool, threadID: String?
    ) async throws -> WorkspaceSearchContentsSnapshot {
        try await forwardGitWorkspaceOps("searching workspace contents", methodName: "searchWorkspaceContents")
            .searchWorkspaceContents(environmentID: environmentID, cwd: cwd, query: query, limit: limit, caseSensitive: caseSensitive, wholeWord: wholeWord, useRegex: useRegex, threadID: threadID)
    }
}

extension CutoverGatedGoatCoreClient: PullRequestCheckLogLoading, GoatGitAndWorkspaceOpsClientProtocol, PullRequestStackMergeCapabilityProviding {}
extension DeferredLiveGoatCoreClient: PullRequestCheckLogLoading, GoatGitAndWorkspaceOpsClientProtocol, PullRequestStackMergeCapabilityProviding {}
