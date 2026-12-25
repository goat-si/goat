import Foundation

/// Thread-safe in-memory counter for appended review comments per `(environmentID, rawThreadID)`,
/// backed by `ComposerDraftStore.live` so comments appear in the thread composer and clear when
/// the draft is sent or the environment disconnects.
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
        // If the composer draft was cleared (e.g. user sent the message), reset the pending counter.
        let scoped = HostScopedThreadID.format(environmentID: environmentID, threadID: rawThreadID)
        let draftKey = ComposerDraftStore.key(environmentID: environmentID, threadID: scoped)
        let hasLiveDraft = !(ComposerDraftStore.live.draft(for: draftKey)?.text.isEmpty ?? true)
        return lock.withLock {
            if !hasLiveDraft {
                commentsByThreadKey.removeValue(forKey: key)
                return 0
            }
            return commentsByThreadKey[key]?.count ?? 0
        }
    }

    func clearEnvironment(_ environmentID: String) {
        let prefix = "\(environmentID)::"
        lock.withLock {
            commentsByThreadKey = commentsByThreadKey.filter { !$0.key.hasPrefix(prefix) }
        }
    }
}

/// Live Thread Review & Git RPC bindings on `LiveGoatCoreClient` aligned with `crates/goat2-contracts`
/// (`git_status`, `list_refs`, `git_run_action`, `git_pull`, `git_create_branch`, `git_checkout_branch`,
/// `handoff_worktree`, `vcs_diff`, `vcs_patch`, `link_thread_pull_request`, `unlink_thread_pull_request`,
/// `watch_thread_pull_request`).
extension LiveGoatCoreClient {
    // MARK: - Helpers

    /// Git work that can move many files or reach the network. The host keeps going after 15 seconds, so a shorter
    /// limit here reports a failure for work that then succeeds.
    static let slowGitTimeoutMs: UInt64 = 120_000

    struct GitThreadContext: Sendable {
        let transportEnvID: String
        let logicalEnvID: String
        let remoteMachine: RemoteMachineWireTarget?
        let rawThreadID: String
        let cwd: String
    }

    func resolveGitThreadContext(_ thread: GoatThreadRef) throws -> GitThreadContext {
        let explicitEnv = thread.environmentId.trimmingCharacters(in: .whitespacesAndNewlines)
        let parsedEnv = HostScopedThreadID.environmentID(from: thread.threadId)
        let panel = try resolvePanelTransport(for: explicitEnv.isEmpty ? parsedEnv : explicitEnv)
        let rawThreadID = HostScopedThreadID.rawThreadID(from: thread.threadId)
        let meta = frames.threadCardMetadata(
            environmentID: panel.transportEnvironmentID,
            rawThreadID: rawThreadID,
            remoteMachineNodeID: panel.remoteMachine?.nodeID
        )
        let cwd: String = {
            if let root = meta?.workspaceRoot?.trimmingCharacters(in: .whitespacesAndNewlines),
               !root.isEmpty, root != "." {
                return root
            }
            if let resolved = pullRequestProjectTargets(
                environmentID: panel.logicalEnvironmentID,
                projectID: meta?.projectID
            ).first?.cwd {
                return resolved
            }
            return "."
        }()
        return GitThreadContext(
            transportEnvID: panel.transportEnvironmentID,
            logicalEnvID: panel.logicalEnvironmentID,
            remoteMachine: panel.remoteMachine,
            rawThreadID: rawThreadID,
            cwd: cwd
        )
    }

    func performGitRPC(
        ctx: GitThreadContext,
        method: String,
        payload: [String: Any],
        clientRequestID: String? = UUID().uuidString,
        timeoutMs: UInt64? = nil
    ) async throws -> String? {
        var wire = payload
        if let remoteMachine = ctx.remoteMachine {
            wire["machine"] = remoteMachine.wireObject
        }
        let encoded = LiveGoatCoreClientProjections.encodeJSON(wire)
        if let timeoutMs {
            return try await performCanonicalRPC(
                environmentID: ctx.transportEnvID,
                method: method,
                paramsJSON: encoded,
                clientRequestID: clientRequestID,
                timeoutMs: timeoutMs
            )
        }
        return try await performCanonicalRPC(
            environmentID: ctx.transportEnvID,
            method: method,
            paramsJSON: encoded,
            clientRequestID: clientRequestID
        )
    }

    /// Parses a PR URL (`https://host/owner/repo/pull/123`), `owner/repo#123`, or bare number into a valid
    /// `PullRequestRef` (`host`, `repository`, `number > 0`). Rejects invalid/non-positive references.
    static func parsePullRequestReference(
        _ input: String,
        fallbackRepo: String?,
        fallbackHost: String = "github.com"
    ) throws -> (ref: [String: Any], url: String?) {
        let trimmed = input.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Enter a valid pull request URL or number.")
        }
        let defaultHost = fallbackHost.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? "github.com" : fallbackHost
        if let parsed = ThreadGitPullRequestRouting.parseChangeRequestURL(trimmed),
           let host = URL(string: trimmed)?.host, !host.isEmpty {
            return (["host": host, "repository": parsed.repository, "number": parsed.number], trimmed)
        }
        if let hashIdx = trimmed.lastIndex(of: "#") {
            let repoPart = String(trimmed[..<hashIdx]).trimmingCharacters(in: .whitespacesAndNewlines)
            let numPart = String(trimmed[trimmed.index(after: hashIdx)...]).trimmingCharacters(in: .whitespacesAndNewlines)
            if let number = Int(numPart), number > 0 {
                let repo = repoPart.isEmpty ? (fallbackRepo ?? "") : repoPart
                guard !repo.isEmpty else {
                    throw GoatCoreError.rpcFailure(message: "Specify owner/repo#number or a full pull request URL.")
                }
                return (["host": defaultHost, "repository": repo, "number": number], nil)
            }
        }
        if let number = Int(trimmed), number > 0 {
            guard let repo = fallbackRepo, !repo.isEmpty else {
                throw GoatCoreError.rpcFailure(message: "Specify owner/repo#number or a full pull request URL.")
            }
            return (["host": defaultHost, "repository": repo, "number": number], nil)
        }
        throw GoatCoreError.rpcFailure(message: "Enter a valid pull request URL or number.")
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

    /// The uncommitted diff with its first files, and every turn the host has a checkpoint for. A turn's own diff is
    /// read when it is opened (loadTurnReviewSection), the branch diff by loadBranchReviewSection.
    public func loadThreadReview(thread: GoatThreadRef) async throws -> ThreadReviewSnapshot {
        let ctx = try resolveGitThreadContext(thread)
        let status = try? await loadThreadGitStatus(thread: thread)
        let root = try await performThreadDiffRPC("vcs_diff", context: ctx, payload: ["scope": "uncommitted"])
        let list = ThreadDiffList(root: root)
        // RN puts the turns first, newest on top (reviewModel.ts buildReviewSectionItems).
        var sections = list.turns.filter { $0.status == "ready" }.sorted { $0.turn > $1.turn }
            .map { ThreadReviewSectionPayload.turnPlaceholder($0, fileCount: $0.fileCount) }
        if !list.files.isEmpty || list.inlinePatch?.isEmpty == false {
            sections.append(try await reviewSection(
                id: "working-tree", kind: .workingTree, title: GoatL10n.string(.gitwriteWorkingTree), subtitle: status?.refName,
                list: list, context: ctx
            ))
        }
        let envLabel = ctx.remoteMachine?.name
            ?? lock.withLock { pairedMachines[ctx.logicalEnvID]?.displayName }
            ?? frames.hostLabel(for: ctx.logicalEnvID)
            ?? ctx.logicalEnvID
        let pendingCount = LiveReviewCommentDraftStore.shared.count(
            environmentID: ctx.logicalEnvID,
            rawThreadID: ctx.rawThreadID
        )
        return ThreadReviewSnapshot(
            thread: thread,
            sections: sections,
            pendingReviewCommentCount: pendingCount,
            isEnvironmentConnected: (try? requireAttachedSocket(for: ctx.transportEnvID)) != nil,
            environmentLabel: envLabel,
            gitStatus: status,
            pendingTurns: list.turns.filter { $0.status != "ready" }
        )
    }

    public func appendReviewCommentDraft(thread: GoatThreadRef, formattedComment: String) async throws {
        try await appendReviewCommentDraft(thread: thread, formattedComment: formattedComment, attachments: [])
    }

    /// Appends the review comment (and any image attachments) directly into `ComposerDraftStore.live`
    /// for the thread so the live composer displays, persists, and sends them on submit. The draft lives on this phone,
    /// so this works without a connection. It never sends a message or a pull request review (P0-03).
    public func appendReviewCommentDraft(
        thread: GoatThreadRef,
        formattedComment: String,
        attachments: [ThreadReviewCommentImageAttachment]
    ) async throws {
        let environmentID: String
        if let named = ThreadReviewSavedComments.environmentID(of: thread) {
            environmentID = named
        } else {
            environmentID = try resolveGitThreadContext(thread).logicalEnvID
        }
        let rawThreadID = HostScopedThreadID.rawThreadID(from: thread.threadId)
        let draftKey = ThreadReviewSavedComments.draftKey(environmentID: environmentID, rawThreadID: rawThreadID)
        let existing = ComposerDraftStore.live.draft(for: draftKey)
        let existingText = existing?.text ?? ""
        let trimmedExisting = existingText.trimmingCharacters(in: .whitespacesAndNewlines)
        let mergedText = trimmedExisting.isEmpty ? formattedComment : "\(existingText)\n\n\(formattedComment)"
        var mergedAttachments = existing?.attachmentItems ?? []

        if !attachments.isEmpty {
            let stagingDir = FileManager.default.temporaryDirectory
                .appendingPathComponent("goat-review-attachments", isDirectory: true)
            try FileManager.default.createDirectory(at: stagingDir, withIntermediateDirectories: true)
            for att in attachments {
                let safeName = att.filename.isEmpty ? "review-\(att.id).png" : att.filename
                let fileURL = stagingDir.appendingPathComponent("\(att.id)-\(safeName)")
                try att.data.write(to: fileURL, options: .atomic)
                mergedAttachments.append(ComposerAttachmentItem(
                    id: att.id,
                    fileName: safeName,
                    mimeType: att.mimeType,
                    sizeLabel: ByteCountFormatter.string(fromByteCount: Int64(att.byteCount), countStyle: .file),
                    localURI: fileURL.absoluteString
                ))
            }
        }

        ComposerDraftStore.live.setDraft(
            mergedText,
            attachments: mergedAttachments,
            for: draftKey,
            pruneUnlisted: false
        )
        ComposerDraftStore.live.postDraftChange(for: draftKey)
        LiveReviewCommentDraftStore.shared.append(
            environmentID: environmentID,
            rawThreadID: rawThreadID,
            comment: formattedComment
        )
        notifyThreadChanged(environmentID: environmentID, rawThreadID: rawThreadID)
    }

    // MARK: - Thread Git Status, Branches & Actions

    public func loadThreadGitStatus(thread: GoatThreadRef) async throws -> ThreadGitStatusSnapshot {
        let ctx = try resolveGitThreadContext(thread)
        let raw = try await performGitRPC(
            ctx: ctx,
            method: "git_status",
            payload: [
                "cwd": ctx.cwd,
                "threadId": ctx.rawThreadID,
                "includePr": true,
                "includeBranchChanges": true,
            ]
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let gs = (root["gitStatus"] as? [String: Any]) ?? root
        return projectGitStatus(
            gs,
            transportEnvID: ctx.transportEnvID,
            envID: ctx.logicalEnvID,
            rawThreadID: ctx.rawThreadID,
            fallbackCwd: ctx.cwd
        )
    }

    public func loadThreadGitBranches(thread: GoatThreadRef, cursor: String?) async throws -> ThreadGitBranchPage {
        try await loadThreadGitBranches(thread: thread, query: nil, cursor: cursor)
    }

    func loadThreadGitBranches(thread: GoatThreadRef, query: String?, cursor: String?) async throws -> ThreadGitBranchPage {
        let ctx = try resolveGitThreadContext(thread)
        var payload: [String: Any] = [
            "cwd": ctx.cwd,
            "threadId": ctx.rawThreadID,
            "limit": 100,
        ]
        if let cursor, let numeric = UInt32(cursor) {
            payload["cursor"] = Int(numeric)
        }
        if let query, !query.isEmpty { payload["query"] = String(query.prefix(256)) }
        let raw = try await performGitRPC(
            ctx: ctx,
            method: "list_refs",
            payload: payload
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
        let ctx = try resolveGitThreadContext(thread)
        var payload: [String: Any] = [
            "cwd": ctx.cwd,
            "threadId": ctx.rawThreadID,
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
        if let draft = input.pullRequest { payload.merge(draft.wireFields) { _, new in new } }
        let progressToken: UUID? = onProgress.map { callback in
            frames.botSettings.gitProgress.register(environmentID: ctx.transportEnvID, cwd: ctx.cwd) { event in
                Task { @MainActor in callback(event) }
            }
        }
        defer {
            if let progressToken {
                frames.botSettings.gitProgress.unregister(environmentID: ctx.transportEnvID, cwd: ctx.cwd, token: progressToken)
            }
        }
        let raw = try await performGitRPC(
            ctx: ctx,
            method: "git_run_action",
            payload: payload,
            timeoutMs: Self.slowGitTimeoutMs
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let actionObj = (root["gitAction"] as? [String: Any]) ?? root
        let prURL = (actionObj["prUrl"] as? String)
            ?? ((actionObj["pr"] as? [String: Any])?["url"] as? String)
        let updatedStatus: ThreadGitStatusSnapshot
        if let statusObj = actionObj["gitStatus"] as? [String: Any] {
            updatedStatus = projectGitStatus(
                statusObj,
                transportEnvID: ctx.transportEnvID,
                envID: ctx.logicalEnvID,
                rawThreadID: ctx.rawThreadID,
                fallbackCwd: ctx.cwd
            )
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
        let ctx = try resolveGitThreadContext(thread)
        let raw = try await performGitRPC(
            ctx: ctx,
            method: "git_pull",
            payload: ["cwd": ctx.cwd, "threadId": ctx.rawThreadID],
            timeoutMs: 60_000
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let updated = try await loadThreadGitStatus(thread: thread)
        let summary = (root["summary"] as? String) ?? "Pulled latest changes"
        return ThreadGitActionOutcome(summary: summary, updatedStatus: updated)
    }

    public func createThreadGitBranch(thread: GoatThreadRef, branchName: String) async throws -> ThreadGitStatusSnapshot {
        let ctx = try resolveGitThreadContext(thread)
        _ = try await performGitRPC(
            ctx: ctx,
            method: "git_create_branch",
            payload: [
                "cwd": ctx.cwd,
                "threadId": ctx.rawThreadID,
                "branch": branchName,
                "checkout": true,
            ],
            timeoutMs: Self.slowGitTimeoutMs
        )
        return try await loadThreadGitStatus(thread: thread)
    }

    public func checkoutThreadGitBranch(thread: GoatThreadRef, branchName: String) async throws -> ThreadGitStatusSnapshot {
        let ctx = try resolveGitThreadContext(thread)
        _ = try await performGitRPC(
            ctx: ctx,
            method: "git_checkout_branch",
            payload: [
                "cwd": ctx.cwd,
                "threadId": ctx.rawThreadID,
                "branch": branchName,
            ],
            timeoutMs: Self.slowGitTimeoutMs
        )
        return try await loadThreadGitStatus(thread: thread)
    }

    /// Moves the thread into an isolated Git worktree via `ClientFrame::HandoffWorktree` (`handoff_worktree`,
    /// `crates/goat2-contracts/src/subscribe/client_frame_thread_edits_memory.rs:181-225`).
    public func createThreadGitWorktree(
        thread: GoatThreadRef,
        input: ThreadGitCreateWorktreeInput
    ) async throws -> ThreadGitStatusSnapshot {
        let ctx = try resolveGitThreadContext(thread)
        var payload: [String: Any] = [
            "threadId": ctx.rawThreadID,
            "branch": input.newBranch,
        ]
        let baseRef = input.baseBranch.trimmingCharacters(in: .whitespacesAndNewlines)
        if !baseRef.isEmpty {
            payload["baseRef"] = baseRef
        }
        _ = try await performGitRPC(
            ctx: ctx,
            method: "handoff_worktree",
            payload: payload,
            timeoutMs: Self.slowGitTimeoutMs
        )
        return try await loadThreadGitStatus(thread: thread)
    }

    public func linkThreadPullRequest(thread: GoatThreadRef, reference: String) async throws -> ThreadGitStatusSnapshot {
        _ = (thread, reference)
        // `link_thread_pull_request` is `LocalUiOnly` on paired phone sockets (`phone_policy.rs:832`).
        throw GoatCoreError.rpcFailure(
            message: "Linking pull requests is only available from GOAT on desktop or web."
        )
    }

    public func unlinkThreadPullRequest(thread: GoatThreadRef, url: String) async throws -> ThreadGitStatusSnapshot {
        _ = (thread, url)
        // `unlink_thread_pull_request` is `LocalUiOnly` on paired phone sockets (`phone_policy.rs:833`).
        throw GoatCoreError.rpcFailure(
            message: "Unlinking pull requests is only available from GOAT on desktop or web."
        )
    }

    public func setThreadPullRequestWatch(
        thread: GoatThreadRef,
        url: String,
        watching: Bool
    ) async throws -> ThreadGitStatusSnapshot {
        let ctx = try resolveGitThreadContext(thread)
        let (prRef, parsedURL) = try Self.parsePullRequestReference(url, fallbackRepo: nil)
        var payload: [String: Any] = [
            "threadId": ctx.rawThreadID,
            "pullRequest": prRef,
            "watching": watching,
        ]
        if let parsedURL { payload["url"] = parsedURL }
        _ = try await performGitRPC(
            ctx: ctx,
            method: "watch_thread_pull_request",
            payload: payload
        )
        return try await loadThreadGitStatus(thread: thread)
    }

    // MARK: - GitStatus Projection

    private func projectGitStatus(
        _ gs: [String: Any],
        transportEnvID: String,
        envID: String,
        rawThreadID: String,
        fallbackCwd: String
    ) -> ThreadGitStatusSnapshot {
        let meta = frames.threadCardMetadata(
            environmentID: transportEnvID,
            rawThreadID: rawThreadID,
            remoteMachineNodeID: envID != transportEnvID ? envID : nil
        )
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
        // `GitStatusResult` (`crates/goat2-contracts/src/forge/git.rs:101-177`) has `pr: Option<PullRequestSummary>`;
        // linked PRs also arrive on `thread_pull_request` / card updates tracked in `runtimeStore`.
        var linked: [ThreadGitLinkedPullRequest] = frames.botSettings.runtimeStore.linkedPullRequests(
            environmentID: envID,
            rawThreadID: rawThreadID
        )
        if let prObj, let parsedFromStatus = LiveThreadRuntimeStore.parseLinkedPR(prObj),
           !linked.contains(where: { $0.url == parsedFromStatus.url }) {
            linked.insert(parsedFromStatus, at: 0)
        }
        if let linkedRaw = gs["linkedPullRequests"] as? [[String: Any]] {
            for item in linkedRaw {
                if let parsed = LiveThreadRuntimeStore.parseLinkedPR(item),
                   !linked.contains(where: { $0.url == parsed.url }) {
                    linked.append(parsed)
                }
            }
        }
        // `GitStatusResult.sourceControlProvider` is an object `{ kind, name, baseUrl }`.
        let providerRaw = (
            ((gs["sourceControlProvider"] as? [String: Any])?["kind"] as? String)
            ?? (gs["sourceControlProviderKind"] as? String)
            ?? (gs["provider"] as? String)
            ?? "github"
        ).lowercased()
        let providerKind = ThreadGitProviderKind(rawValue: providerRaw) ?? .github
        let scopes = frames.botSettings.snapshot(for: transportEnvID).scopes
        // Rust phone policy (`crates/goat2-host-ws/src/ws/phone_policy.rs:331,367,420-445,832-833`):
        // - Git/PR source-control mutations require `"source-control:write"`.
        // - `HandoffWorktree` and `WatchThreadPullRequest` require `"orchestration:operate"`.
        // - `LinkThreadPullRequest` and `UnlinkThreadPullRequest` are `PhoneFramePolicy::LocalUiOnly`
        //   on paired phone sockets, so `canLinkPullRequests` stays false until host policy admits them.
        let canWriteSourceControl = scopes.map { $0.contains("source-control:write") } ?? false
        let canOperate = scopes.map { $0.contains("orchestration:operate") } ?? false
        let capabilities = ThreadGitCapabilities(
            canWriteSourceControl: canWriteSourceControl,
            canChangeThreadBranch: canWriteSourceControl,
            canManageBranchRefs: canWriteSourceControl,
            canCreateWorktree: canOperate,
            gitPullSupported: true,
            gitTextGenerationAvailable: true,
            canLinkPullRequests: false,
            canWatchPullRequests: canOperate
        )
        return ThreadGitStatusSnapshot(
            isRepo: (gs["isRepo"] as? Bool) ?? true,
            refName: (gs["refName"] as? String) ?? (gs["branch"] as? String) ?? meta?.currentBranch,
            isDefaultRef: (gs["isDefaultRef"] as? Bool) ?? (gs["isDefaultBranch"] as? Bool) ?? false,
            hasPrimaryRemote: (gs["hasPrimaryRemote"] as? Bool) ?? (gs["hasOriginRemote"] as? Bool) ?? true,
            hasUpstream: (gs["hasUpstream"] as? Bool) ?? ((gs["upstreamRef"] as? String) != nil) || ((gs["upstream"] as? String) != nil),
            hasWorkingTreeChanges: (gs["hasWorkingTreeChanges"] as? Bool) ?? !files.isEmpty,
            workingTreeFiles: files,
            aheadCount: (gs["aheadCount"] as? Int) ?? 0,
            behindCount: (gs["behindCount"] as? Int) ?? 0,
            aheadOfDefaultCount: gs["aheadOfDefaultCount"] as? Int,
            pr: prInfo,
            sourceControlProviderKind: providerKind,
            worktreePath: (gs["worktreePath"] as? String) ?? meta?.workspaceRoot ?? fallbackCwd,
            projectId: meta?.projectID,
            repository: (gs["repository"] as? String) ?? prInfo?.repository,
            linkedPullRequests: linked,
            capabilities: capabilities
        )
    }
}
