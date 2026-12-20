import Foundation

/// Thread-safe in-memory review comment draft store per thread so `appendReviewCommentDraft`
/// feeds `loadThreadReview`'s `pendingReviewCommentCount` and composer draft inspection on live hosts.
final class LiveReviewCommentDraftStore: @unchecked Sendable {
    static let shared = LiveReviewCommentDraftStore()
    private let lock = NSLock()
    private var commentsByThreadKey: [String: [String]] = [:]

    func append(environmentID: String, rawThreadID: String, comment: String) {
        let key = "\(environmentID)::\(rawThreadID)"
        lock.withLock {
            commentsByThreadKey[key, default: []].append(comment)
        }
    }

    func count(environmentID: String, rawThreadID: String) -> Int {
        let key = "\(environmentID)::\(rawThreadID)"
        return lock.withLock { commentsByThreadKey[key]?.count ?? 0 }
    }

    func comments(environmentID: String, rawThreadID: String) -> [String] {
        let key = "\(environmentID)::\(rawThreadID)"
        return lock.withLock { commentsByThreadKey[key] ?? [] }
    }
}

/// Live Thread Review & Git RPC bindings on `LiveGoatCoreClient` aligned with `crates/goat2-contracts`
/// (`git_status`, `list_refs`, `git_run_action`, `git_pull`, `git_create_branch`, `git_checkout_branch`,
/// `vcs_diff`, `vcs_patch`, `link_thread_pull_request`, `unlink_thread_pull_request`, `watch_thread_pull_request`).
extension LiveGoatCoreClient {
    // MARK: - Helpers

    func resolveGitThreadContext(_ thread: GoatThreadRef) throws -> (envID: String, rawThreadID: String, cwd: String) {
        let explicitEnv = thread.environmentId.trimmingCharacters(in: .whitespacesAndNewlines)
        let parsedEnv = HostScopedThreadID.environmentID(from: thread.threadId)
        let envID = try resolveEnvironmentID(explicit: explicitEnv.isEmpty ? parsedEnv : explicitEnv)
        let rawThreadID = HostScopedThreadID.rawThreadID(from: thread.threadId)
        let meta = frames.threadCardMetadata(environmentID: envID, rawThreadID: rawThreadID)
        let cwd: String = {
            if let root = meta?.workspaceRoot?.trimmingCharacters(in: .whitespacesAndNewlines), !root.isEmpty {
                return root
            }
            if let projectID = meta?.projectID,
               let proj = frames.catalog.liveProjects(environmentID: envID).first(where: { $0.id == projectID }) {
                let root = proj.workspaceRoot.trimmingCharacters(in: .whitespacesAndNewlines)
                if !root.isEmpty {
                    return root
                }
            }
            return "."
        }()
        return (envID, rawThreadID, cwd)
    }

    private static func parsePullRequestReference(_ input: String, fallbackRepo: String?) -> (ref: [String: Any], url: String?) {
        let trimmed = input.trimmingCharacters(in: .whitespacesAndNewlines)
        // GitHub / GitLab URL form: https://host/owner/repo/pull/123
        if let parsedURL = URL(string: trimmed), let host = parsedURL.host {
            let parts = parsedURL.pathComponents.filter { $0 != "/" }
            if parts.count >= 4, let number = Int(parts[3]) {
                let repo = "\(parts[0])/\(parts[1])"
                return (["host": host, "repository": repo, "number": number], trimmed)
            }
        }
        // owner/repo#123
        if let hashIdx = trimmed.lastIndex(of: "#") {
            let repoPart = String(trimmed[..<hashIdx]).trimmingCharacters(in: .whitespacesAndNewlines)
            let numPart = String(trimmed[trimmed.index(after: hashIdx)...]).trimmingCharacters(in: .whitespacesAndNewlines)
            if let number = Int(numPart) {
                let repo = repoPart.isEmpty ? (fallbackRepo ?? "") : repoPart
                return (["repository": repo, "number": number], nil)
            }
        }
        // Bare number
        if let number = Int(trimmed) {
            return (["repository": fallbackRepo ?? "", "number": number], nil)
        }
        return (["repository": fallbackRepo ?? "", "number": 0], trimmed.isEmpty ? nil : trimmed)
    }

    private static func wireGitStackedAction(_ action: ThreadGitStackedAction) -> String {
        switch action {
        case .commit: return "commit"
        case .push: return "push"
        case .createPR: return "create_pr"
        case .commitPush: return "commit_push"
        case .commitPushPR: return "commit_push_pr"
        }
    }

    private static func gitActionToastTitle(_ action: ThreadGitStackedAction, hadPR: Bool) -> String {
        switch action {
        case .commit: return "Committed changes"
        case .push: return "Pushed branch"
        case .createPR: return hadPR ? "Updated pull request" : "Created pull request"
        case .commitPush: return "Committed and pushed"
        case .commitPushPR: return hadPR ? "Committed, pushed, and updated PR" : "Committed, pushed, and opened PR"
        }
    }

    // MARK: - Thread Review

    public func loadThreadReview(thread: GoatThreadRef) async throws -> ThreadReviewSnapshot {
        let (envID, rawThreadID, _) = try resolveGitThreadContext(thread)
        let status = try? await loadThreadGitStatus(thread: thread)
        let diffParams = LiveGoatCoreClientProjections.encodeJSON([
            "threadId": rawThreadID,
            "scope": "uncommitted",
        ])
        let rawDiff = try await performCanonicalRPC(
            environmentID: envID,
            method: "vcs_diff",
            paramsJSON: diffParams
        )
        let diffRoot = LiveGoatCoreClientProjections.parseJSONObject(rawDiff) ?? [:]
        let rawFiles = (diffRoot["files"] as? [[String: Any]]) ?? []
        let fileStats: [ThreadReviewFileStat] = rawFiles.compactMap { dict in
            guard let path = (dict["path"] as? String) ?? (dict["newPath"] as? String), !path.isEmpty else {
                return nil
            }
            return ThreadReviewFileStat(
                path: path,
                additions: (dict["additions"] as? Int) ?? (dict["insertions"] as? Int) ?? 0,
                deletions: (dict["deletions"] as? Int) ?? 0
            )
        }
        var patchText: String? = diffRoot["patch"] as? String
        if patchText == nil, !fileStats.isEmpty,
           let fromRef = diffRoot["from"] as? String,
           let toRef = diffRoot["to"] as? String {
            let patchParams = LiveGoatCoreClientProjections.encodeJSON([
                "threadId": rawThreadID,
                "from": fromRef,
                "to": toRef,
                "paths": fileStats.prefix(50).map(\.path),
            ])
            if let rawPatch = try? await performCanonicalRPC(
                environmentID: envID,
                method: "vcs_patch",
                paramsJSON: patchParams
            ),
               let patchObj = LiveGoatCoreClientProjections.parseJSONObject(rawPatch) {
                patchText = (patchObj["patch"] as? String) ?? (patchObj["diff"] as? String)
            }
        }
        var sections: [ThreadReviewSectionPayload] = []
        if !fileStats.isEmpty || (patchText?.isEmpty == false) {
            sections.append(ThreadReviewSectionPayload(
                id: "working-tree",
                kind: .workingTree,
                title: "Working tree",
                subtitle: status?.refName,
                diff: patchText,
                diffHash: diffRoot["diffHash"] as? String,
                files: fileStats,
                truncated: (diffRoot["truncated"] as? Bool) ?? false,
                baseRef: diffRoot["from"] as? String,
                headRef: diffRoot["to"] as? String
            ))
        }
        let envLabel = lock.withLock { pairedMachines[envID]?.displayName }
            ?? frames.hostLabel(for: envID)
            ?? envID
        let pendingCount = LiveReviewCommentDraftStore.shared.count(environmentID: envID, rawThreadID: rawThreadID)
        return ThreadReviewSnapshot(
            thread: thread,
            sections: sections,
            pendingReviewCommentCount: pendingCount,
            isEnvironmentConnected: (try? requireAttachedSocket(for: envID)) != nil,
            environmentLabel: envLabel,
            gitStatus: status
        )
    }

    public func appendReviewCommentDraft(thread: GoatThreadRef, formattedComment: String) async throws {
        try await appendReviewCommentDraft(thread: thread, formattedComment: formattedComment, attachments: [])
    }

    public func appendReviewCommentDraft(
        thread: GoatThreadRef,
        formattedComment: String,
        attachments: [ThreadReviewCommentImageAttachment]
    ) async throws {
        let (envID, rawThreadID, _) = try resolveGitThreadContext(thread)
        _ = try requireAttachedSocket(for: envID)
        let suffix = attachments.isEmpty ? "" : "\n[\(attachments.count) attachment\(attachments.count == 1 ? "" : "s")]"
        LiveReviewCommentDraftStore.shared.append(
            environmentID: envID,
            rawThreadID: rawThreadID,
            comment: formattedComment + suffix
        )
        notifyThreadChanged(environmentID: envID, rawThreadID: rawThreadID)
    }

    // MARK: - Thread Git Status, Branches & Actions

    public func loadThreadGitStatus(thread: GoatThreadRef) async throws -> ThreadGitStatusSnapshot {
        let (envID, rawThreadID, cwd) = try resolveGitThreadContext(thread)
        let params = LiveGoatCoreClientProjections.encodeJSON([
            "cwd": cwd,
            "threadId": rawThreadID,
            "includePr": true,
            "includeBranchChanges": true,
        ])
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "git_status",
            paramsJSON: params,
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let gs = (root["gitStatus"] as? [String: Any]) ?? root
        return projectGitStatus(gs, envID: envID, rawThreadID: rawThreadID, fallbackCwd: cwd)
    }

    public func loadThreadGitBranches(thread: GoatThreadRef, cursor: String?) async throws -> ThreadGitBranchPage {
        let (envID, rawThreadID, cwd) = try resolveGitThreadContext(thread)
        var payload: [String: Any] = [
            "cwd": cwd,
            "threadId": rawThreadID,
            "limit": 100,
        ]
        if let cursor, let numeric = UInt32(cursor) {
            payload["cursor"] = Int(numeric)
        }
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "list_refs",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let container = (root["listRefs"] as? [String: Any]) ?? root
        let rawRefs = (container["refs"] as? [[String: Any]])
            ?? (container["branches"] as? [[String: Any]])
            ?? []
        let branches: [ThreadGitBranchEntry] = rawRefs.compactMap { item in
            guard let name = (item["name"] as? String), !name.isEmpty else { return nil }
            let kind = ((item["kind"] as? String) ?? "").lowercased()
            return ThreadGitBranchEntry(
                name: name,
                current: (item["current"] as? Bool) ?? (item["isCurrent"] as? Bool) ?? false,
                isDefault: (item["isDefault"] as? Bool) ?? false,
                isRemote: (item["isRemote"] as? Bool) ?? (kind == "remote"),
                worktreePath: item["worktreePath"] as? String
            )
        }
        let nextCursor: String? = {
            if let s = container["nextCursor"] as? String, !s.isEmpty { return s }
            if let n = container["nextCursor"] as? Int { return String(n) }
            return nil
        }()
        return ThreadGitBranchPage(branches: branches, nextCursor: nextCursor)
    }

    public func runThreadGitAction(thread: GoatThreadRef, input: ThreadGitActionRequest) async throws -> ThreadGitActionOutcome {
        try await runThreadGitAction(thread: thread, input: input, onProgress: nil)
    }

    public func runThreadGitAction(
        thread: GoatThreadRef,
        input: ThreadGitActionRequest,
        onProgress: (@MainActor @Sendable (ThreadGitActionProgressEvent) -> Void)?
    ) async throws -> ThreadGitActionOutcome {
        let (envID, rawThreadID, cwd) = try resolveGitThreadContext(thread)
        var payload: [String: Any] = [
            "cwd": cwd,
            "threadId": rawThreadID,
            "action": Self.wireGitStackedAction(input.action),
        ]
        if let msg = input.commitMessage?.trimmingCharacters(in: .whitespacesAndNewlines), !msg.isEmpty {
            payload["commitMessage"] = msg
        }
        if input.featureBranch {
            payload["featureBranch"] = true
        }
        if let paths = input.filePaths, !paths.isEmpty {
            payload["filePaths"] = paths
        }
        let progressToken: UUID? = onProgress.map { callback in
            frames.botSettings.gitProgress.register(environmentID: envID, rawThreadID: rawThreadID) { event in
                Task { @MainActor in callback(event) }
            }
        }
        defer {
            if let progressToken {
                frames.botSettings.gitProgress.unregister(environmentID: envID, rawThreadID: rawThreadID, token: progressToken)
            }
        }
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "git_run_action",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString,
            timeoutMs: 120_000
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let actionObj = (root["gitAction"] as? [String: Any]) ?? root
        let prURL = (actionObj["prUrl"] as? String)
            ?? ((actionObj["pr"] as? [String: Any])?["url"] as? String)
        let updatedStatus: ThreadGitStatusSnapshot
        if let statusObj = actionObj["gitStatus"] as? [String: Any] {
            updatedStatus = projectGitStatus(statusObj, envID: envID, rawThreadID: rawThreadID, fallbackCwd: cwd)
        } else {
            updatedStatus = try await loadThreadGitStatus(thread: thread)
        }
        let summary = (actionObj["summary"] as? String)
            ?? Self.gitActionToastTitle(input.action, hadPR: updatedStatus.pr != nil)
        return ThreadGitActionOutcome(
            summary: summary,
            description: actionObj["description"] as? String,
            updatedStatus: updatedStatus,
            prURL: prURL ?? updatedStatus.pr?.url
        )
    }

    public func pullThreadGitBranch(thread: GoatThreadRef) async throws -> ThreadGitActionOutcome {
        let (envID, rawThreadID, cwd) = try resolveGitThreadContext(thread)
        let params = LiveGoatCoreClientProjections.encodeJSON([
            "cwd": cwd,
            "threadId": rawThreadID,
        ])
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "git_pull",
            paramsJSON: params,
            clientRequestID: UUID().uuidString,
            timeoutMs: 60_000
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let updated = try await loadThreadGitStatus(thread: thread)
        let summary = (root["summary"] as? String) ?? "Pulled latest changes"
        return ThreadGitActionOutcome(summary: summary, updatedStatus: updated)
    }

    public func createThreadGitBranch(thread: GoatThreadRef, branchName: String) async throws -> ThreadGitStatusSnapshot {
        let (envID, rawThreadID, cwd) = try resolveGitThreadContext(thread)
        let params = LiveGoatCoreClientProjections.encodeJSON([
            "cwd": cwd,
            "threadId": rawThreadID,
            "branch": branchName,
            "checkout": true,
        ])
        _ = try await performCanonicalRPC(
            environmentID: envID,
            method: "git_create_branch",
            paramsJSON: params,
            clientRequestID: UUID().uuidString
        )
        return try await loadThreadGitStatus(thread: thread)
    }

    public func checkoutThreadGitBranch(thread: GoatThreadRef, branchName: String) async throws -> ThreadGitStatusSnapshot {
        let (envID, rawThreadID, cwd) = try resolveGitThreadContext(thread)
        let params = LiveGoatCoreClientProjections.encodeJSON([
            "cwd": cwd,
            "threadId": rawThreadID,
            "branch": branchName,
        ])
        _ = try await performCanonicalRPC(
            environmentID: envID,
            method: "git_checkout_branch",
            paramsJSON: params,
            clientRequestID: UUID().uuidString
        )
        return try await loadThreadGitStatus(thread: thread)
    }

    public func createThreadGitWorktree(
        thread: GoatThreadRef,
        input: ThreadGitCreateWorktreeInput
    ) async throws -> ThreadGitStatusSnapshot {
        let (envID, rawThreadID, cwd) = try resolveGitThreadContext(thread)
        let params = LiveGoatCoreClientProjections.encodeJSON([
            "cwd": cwd,
            "threadId": rawThreadID,
            "branch": input.newBranch,
            "startPoint": input.baseBranch,
            "checkout": true,
        ])
        _ = try await performCanonicalRPC(
            environmentID: envID,
            method: "git_create_branch",
            paramsJSON: params,
            clientRequestID: UUID().uuidString
        )
        return try await loadThreadGitStatus(thread: thread)
    }

    public func linkThreadPullRequest(thread: GoatThreadRef, reference: String) async throws -> ThreadGitStatusSnapshot {
        let (envID, rawThreadID, _) = try resolveGitThreadContext(thread)
        let (prRef, url) = Self.parsePullRequestReference(reference, fallbackRepo: nil)
        var payload: [String: Any] = [
            "threadId": rawThreadID,
            "pullRequest": prRef,
        ]
        if let url { payload["url"] = url }
        _ = try await performCanonicalRPC(
            environmentID: envID,
            method: "link_thread_pull_request",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        return try await loadThreadGitStatus(thread: thread)
    }

    public func unlinkThreadPullRequest(thread: GoatThreadRef, url: String) async throws -> ThreadGitStatusSnapshot {
        let (envID, rawThreadID, _) = try resolveGitThreadContext(thread)
        let (prRef, _) = Self.parsePullRequestReference(url, fallbackRepo: nil)
        let params = LiveGoatCoreClientProjections.encodeJSON([
            "threadId": rawThreadID,
            "pullRequest": prRef,
        ])
        _ = try await performCanonicalRPC(
            environmentID: envID,
            method: "unlink_thread_pull_request",
            paramsJSON: params,
            clientRequestID: UUID().uuidString
        )
        return try await loadThreadGitStatus(thread: thread)
    }

    public func setThreadPullRequestWatch(
        thread: GoatThreadRef,
        url: String,
        watching: Bool
    ) async throws -> ThreadGitStatusSnapshot {
        let (envID, rawThreadID, _) = try resolveGitThreadContext(thread)
        let (prRef, parsedURL) = Self.parsePullRequestReference(url, fallbackRepo: nil)
        var payload: [String: Any] = [
            "threadId": rawThreadID,
            "pullRequest": prRef,
            "watching": watching,
        ]
        if let parsedURL { payload["url"] = parsedURL }
        _ = try await performCanonicalRPC(
            environmentID: envID,
            method: "watch_thread_pull_request",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        return try await loadThreadGitStatus(thread: thread)
    }

    // MARK: - GitStatus Projection

    private func projectGitStatus(
        _ gs: [String: Any],
        envID: String,
        rawThreadID: String,
        fallbackCwd: String
    ) -> ThreadGitStatusSnapshot {
        let meta = frames.threadCardMetadata(environmentID: envID, rawThreadID: rawThreadID)
        let workingTree = gs["workingTree"] as? [String: Any]
        let rawFiles = (workingTree?["files"] as? [[String: Any]])
            ?? (gs["workingTreeFiles"] as? [[String: Any]])
            ?? []
        let files: [ThreadGitWorkingTreeFile] = rawFiles.compactMap { f in
            guard let path = f["path"] as? String, !path.isEmpty else { return nil }
            return ThreadGitWorkingTreeFile(
                path: path,
                insertions: (f["insertions"] as? Int) ?? (f["additions"] as? Int) ?? 0,
                deletions: (f["deletions"] as? Int) ?? 0
            )
        }
        let prObj = gs["pr"] as? [String: Any]
        let prInfo: ThreadGitPullRequestInfo? = prObj.map { p in
            ThreadGitPullRequestInfo(
                number: p["number"] as? Int,
                state: p["state"] as? String,
                url: p["url"] as? String,
                title: p["title"] as? String,
                repository: (p["repository"] as? String) ?? (gs["repository"] as? String),
                projectId: meta?.projectID
            )
        }
        let linkedRaw = (gs["linkedPullRequests"] as? [[String: Any]]) ?? []
        let linked: [ThreadGitLinkedPullRequest] = linkedRaw.compactMap { item in
            guard let url = item["url"] as? String, !url.isEmpty else { return nil }
            return ThreadGitLinkedPullRequest(
                repository: (item["repository"] as? String) ?? (gs["repository"] as? String) ?? "",
                number: (item["number"] as? Int) ?? 0,
                url: url,
                title: item["title"] as? String,
                state: (item["state"] as? String)?.lowercased(),
                isDraft: (item["isDraft"] as? Bool) ?? false,
                checksState: item["checksState"] as? String,
                additions: (item["additions"] as? Int) ?? 0,
                deletions: (item["deletions"] as? Int) ?? 0,
                isWatching: (item["isWatching"] as? Bool) ?? (item["watching"] as? Bool) ?? false,
                hasConflicts: (item["hasConflicts"] as? Bool) ?? false,
                source: item["source"] as? String,
                stackSize: item["stackSize"] as? Int,
                depth: (item["depth"] as? Int) ?? 0,
                projectId: meta?.projectID
            )
        }
        let providerRaw = ((gs["sourceControlProviderKind"] as? String) ?? (gs["provider"] as? String) ?? "github").lowercased()
        let providerKind = ThreadGitProviderKind(rawValue: providerRaw) ?? .github
        let scopes = frames.botSettings.snapshot(for: envID).scopes
        let canWrite = scopes.map { $0.contains("vcs:write") || $0.contains("orchestration:operate") } ?? true
        let capabilities = ThreadGitCapabilities(
            canWriteSourceControl: canWrite,
            canChangeThreadBranch: canWrite,
            canManageBranchRefs: canWrite,
            canCreateWorktree: canWrite,
            gitPullSupported: true,
            gitTextGenerationAvailable: true,
            canLinkPullRequests: true,
            canWatchPullRequests: true
        )
        return ThreadGitStatusSnapshot(
            isRepo: (gs["isRepo"] as? Bool) ?? true,
            refName: (gs["branch"] as? String) ?? (gs["refName"] as? String) ?? meta?.currentBranch,
            isDefaultRef: (gs["isDefaultBranch"] as? Bool) ?? (gs["isDefaultRef"] as? Bool) ?? false,
            hasPrimaryRemote: (gs["hasOriginRemote"] as? Bool) ?? (gs["hasPrimaryRemote"] as? Bool) ?? true,
            hasUpstream: (gs["hasUpstream"] as? Bool) ?? ((gs["upstream"] as? String) != nil),
            hasWorkingTreeChanges: (gs["hasWorkingTreeChanges"] as? Bool) ?? !files.isEmpty,
            workingTreeFiles: files,
            aheadCount: (gs["aheadCount"] as? Int) ?? 0,
            behindCount: (gs["behindCount"] as? Int) ?? 0,
            aheadOfDefaultCount: gs["aheadOfDefaultCount"] as? Int,
            pr: prInfo,
            sourceControlProviderKind: providerKind,
            worktreePath: (gs["worktreePath"] as? String) ?? meta?.workspaceRoot ?? fallbackCwd,
            projectId: meta?.projectID,
            repository: gs["repository"] as? String,
            linkedPullRequests: linked,
            capabilities: capabilities
        )
    }
}
