import Foundation

/// M4-A Developer Surface implementations (`Diff`, `Files`, `Terminal`, `Pull Requests`)
/// for `LiveGoatCoreClient`, aligned strictly with `crates/goat2-contracts` closed `ClientFrame` schemas.
extension LiveGoatCoreClient {
    // MARK: - Diff Viewer

    public func loadDiffSnapshot(threadID: String?, scope: DiffScope) async throws -> DiffSnapshot {
        let (envID, rawThreadID) = try resolveEnvironmentAndThread(scopedOrRawThreadID: threadID)
        let params = LiveGoatCoreClientProjections.encodeJSON([
            "threadId": rawThreadID,
            "scope": Self.wireDiffScope(scope),
        ])
        let raw = try await performCanonicalRPC(environmentID: envID, method: "vcs_diff", paramsJSON: params)
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw)
        let filesArr = (root?["files"] as? [[String: Any]]) ?? []
        var totalAdd = 0
        var totalDel = 0
        let files: [DiffFileSummaryItem] = filesArr.compactMap { dict in
            guard let path = (dict["path"] as? String) ?? (dict["newPath"] as? String), !path.isEmpty else {
                return nil
            }
            let add = (dict["additions"] as? Int) ?? 0
            let del = (dict["deletions"] as? Int) ?? 0
            totalAdd += add
            totalDel += del
            let statusStr = ((dict["status"] as? String) ?? (dict["changeType"] as? String) ?? "modified").lowercased()
            let status: DiffFileStatus
            switch statusStr {
            case "added", "a": status = .added
            case "deleted", "d": status = .deleted
            case "renamed", "r": status = .renamed
            case "binary", "b": status = .binary
            default: status = .modified
            }
            return DiffFileSummaryItem(
                path: path,
                oldPath: dict["oldPath"] as? String,
                status: status,
                additions: add,
                deletions: del,
                isBinary: (dict["isBinary"] as? Bool) ?? (status == .binary),
                isTruncated: (dict["isTruncated"] as? Bool) ?? false,
                reviewed: (dict["reviewed"] as? Bool) ?? false,
                syntaxHint: (dict["syntaxHint"] as? String) ?? "text"
            )
        }
        return DiffSnapshot(
            scope: scope,
            revision: LiveGoatCoreClientProjections.uint64Value(root?["revision"]) ?? 1,
            totalFiles: files.count,
            reviewedFiles: files.filter(\.reviewed).count,
            totalAdditions: totalAdd,
            totalDeletions: totalDel,
            files: files
        )
    }

    public func loadDiffFile(threadID: String?, scope: DiffScope, path: String) async throws -> DiffFileDetail {
        let (envID, rawThreadID) = try resolveEnvironmentAndThread(scopedOrRawThreadID: threadID)
        let fromRef = scope == .branchBase ? "merge-base" : (scope == .staged ? "HEAD" : "INDEX")
        let toRef = scope == .staged ? "INDEX" : "WORKTREE"
        let params = LiveGoatCoreClientProjections.encodeJSON([
            "threadId": rawThreadID,
            "from": fromRef,
            "to": toRef,
            "oldPath": path,
            "newPath": path,
            "changeType": "change",
        ])
        let raw = try await performCanonicalRPC(environmentID: envID, method: "vcs_diff_file_contents", paramsJSON: params)
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw)
        let hunksArr = (root?["hunks"] as? [[String: Any]]) ?? []
        let hunks: [DiffHunkItem] = hunksArr.enumerated().map { idx, hunk in
            let lineDicts = (hunk["lines"] as? [[String: Any]]) ?? []
            let lines = lineDicts.map { l -> DiffLineItem in
                let kindStr = (l["kind"] as? String ?? "context").lowercased()
                let kind: DiffLineKind
                switch kindStr {
                case "addition", "add", "+": kind = .addition
                case "deletion", "del", "-": kind = .deletion
                case "no_newline": kind = .noNewline
                default: kind = .context
                }
                return DiffLineItem(
                    kind: kind,
                    oldLine: l["oldLine"] as? Int,
                    newLine: l["newLine"] as? Int,
                    content: (l["content"] as? String) ?? ""
                )
            }
            return DiffHunkItem(
                header: (hunk["header"] as? String) ?? "@@ -\(idx + 1),1 +\(idx + 1),1 @@",
                heading: hunk["heading"] as? String,
                oldStart: (hunk["oldStart"] as? Int) ?? 1,
                oldCount: (hunk["oldCount"] as? Int) ?? lines.count,
                newStart: (hunk["newStart"] as? Int) ?? 1,
                newCount: (hunk["newCount"] as? Int) ?? lines.count,
                lines: lines
            )
        }
        let summary = DiffFileSummaryItem(
            path: path,
            status: .modified,
            additions: hunks.flatMap(\.lines).filter { $0.kind == .addition }.count,
            deletions: hunks.flatMap(\.lines).filter { $0.kind == .deletion }.count,
            isBinary: (root?["isBinary"] as? Bool) ?? false,
            isTruncated: (root?["truncated"] as? Bool) ?? false
        )
        return DiffFileDetail(summary: summary, truncationReason: root?["truncationReason"] as? String, hunks: hunks)
    }

    public func toggleDiffFileReviewed(threadID: String?, scope: DiffScope, path: String) async throws -> Bool {
        let (envID, _) = try resolveEnvironmentAndThread(scopedOrRawThreadID: threadID)
        let nextState = toggleReviewedDiffFileState(key: "\(envID)::\(scope.rawValue)::\(path)")
        if let prRef = firstKnownPullRequestRef() {
            let params = LiveGoatCoreClientProjections.encodeJSON(["cwd": ".", "pullRequest": prRef, "input": ["path": path, "viewed": nextState]])
            _ = try? await performCanonicalRPC(environmentID: envID, method: "pull_request_set_file_viewed", paramsJSON: params, clientRequestID: UUID().uuidString)
        }
        return nextState
    }

    public func loadDiffReviewComments(threadID: String?, path: String) async throws -> [PrReviewCommentItem] {
        // Review comments are surfaced via `pull_request_get`; filter any cached comments matching `path`.
        cachedReviewComments(forPath: path)
    }

    // MARK: - Files Browser

    public func loadFilesSnapshot(threadID: String?, dirPath: String) async throws -> FilesSnapshot {
        let (envID, _) = try resolveEnvironmentAndThread(scopedOrRawThreadID: threadID)
        let normalizedDir = dirPath.trimmingCharacters(in: .whitespacesAndNewlines)
        let params = LiveGoatCoreClientProjections.encodeJSON(["cwd": ".", "directoryPath": normalizedDir.isEmpty ? "." : normalizedDir])
        let raw = try await performCanonicalRPC(environmentID: envID, method: "workspace_list_entries", paramsJSON: params, clientRequestID: UUID().uuidString)
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw)
        let entriesArr = (root?["entries"] as? [[String: Any]]) ?? []
        let items: [FileTreeEntryItem] = entriesArr.compactMap { dict in
            guard let path = (dict["path"] as? String) ?? (dict["relativePath"] as? String), !path.isEmpty else {
                return nil
            }
            let name = (dict["name"] as? String) ?? URL(fileURLWithPath: path).lastPathComponent
            let kindStr = (dict["kind"] as? String ?? "file").lowercased()
            let kind: FileEntryKind = kindStr == "directory" || kindStr == "dir"
                ? .directory
                : (kindStr == "symlink" ? .symlink : .file)
            let depth = path.split(separator: "/").count - 1
            return FileTreeEntryItem(
                path: path,
                name: name,
                kind: kind,
                depth: max(0, depth),
                sizeBytes: LiveGoatCoreClientProjections.uint64Value(dict["sizeBytes"]),
                ignored: (dict["ignored"] as? Bool) ?? false,
                expanded: false,
                loaded: true
            )
        }
        return FilesSnapshot(
            revision: LiveGoatCoreClientProjections.uint64Value(root?["revision"]) ?? 1,
            cachedDirectoryCount: 1,
            cachedPreviewCount: 0,
            visibleEntries: items
        )
    }

    public func setDirectoryExpanded(threadID: String?, dirPath: String, expanded: Bool) async throws -> FilesSnapshot {
        try await loadFilesSnapshot(threadID: threadID, dirPath: expanded ? dirPath : ".")
    }

    public func loadFilePreview(
        threadID: String?,
        path: String,
        startLine: Int,
        endLine: Int
    ) async throws -> FilePreviewResult {
        let (envID, _) = try resolveEnvironmentAndThread(scopedOrRawThreadID: threadID)
        let params = LiveGoatCoreClientProjections.encodeJSON(["cwd": ".", "relativePath": path])
        let raw = try await performCanonicalRPC(environmentID: envID, method: "workspace_read_file", paramsJSON: params, clientRequestID: UUID().uuidString)
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw)
        let content = (root?["content"] as? String) ?? (root?["text"] as? String) ?? ""
        let isBinary = (root?["isBinary"] as? Bool) ?? false
        let totalBytes = LiveGoatCoreClientProjections.uint64Value(root?["totalBytes"]) ?? UInt64(content.utf8.count)
        let allLines = content.components(separatedBy: "\n")
        let lower = max(1, startLine)
        let upper = min(allLines.count, max(lower, endLine))
        let sliced: [FileLineItem] = isBinary || allLines.isEmpty ? [] : (lower...upper).map { idx in
            FileLineItem(lineNumber: idx, text: allLines[idx - 1])
        }
        let meta = FilePreviewMetaItem(
            path: path,
            totalBytes: totalBytes,
            totalLines: allLines.count,
            isBinary: isBinary,
            truncated: upper < allLines.count
        )
        let slice = isBinary ? nil : FileLineSliceItem(
            path: path,
            startLine: lower,
            endLine: upper,
            totalLines: allLines.count,
            isBinary: false,
            hasMore: upper < allLines.count,
            lines: sliced
        )
        return FilePreviewResult(meta: meta, slice: slice, syntaxHint: URL(fileURLWithPath: path).pathExtension)
    }

    public func searchFiles(threadID: String?, query: String, limit: Int) async throws -> [FileSearchMatchItem] {
        let (envID, _) = try resolveEnvironmentAndThread(scopedOrRawThreadID: threadID)
        let params = LiveGoatCoreClientProjections.encodeJSON(["input": ["cwd": ".", "query": query, "limit": max(1, limit)]])
        let raw = try await performCanonicalRPC(environmentID: envID, method: "workspace_search_entries", paramsJSON: params, clientRequestID: UUID().uuidString)
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw)
        let matches = (root?["entries"] as? [[String: Any]]) ?? (root?["matches"] as? [[String: Any]]) ?? []
        return matches.compactMap { dict in
            guard let path = (dict["path"] as? String) ?? (dict["relativePath"] as? String), !path.isEmpty else {
                return nil
            }
            let name = (dict["name"] as? String) ?? URL(fileURLWithPath: path).lastPathComponent
            let kindStr = (dict["kind"] as? String ?? "file").lowercased()
            let kind: FileEntryKind = kindStr == "directory" ? .directory : (kindStr == "symlink" ? .symlink : .file)
            return FileSearchMatchItem(path: path, name: name, kind: kind, score: (dict["score"] as? Int) ?? 1)
        }
    }

    public func invalidateFilePath(threadID: String?, path: String) async throws -> FilesSnapshot {
        try await loadFilesSnapshot(threadID: threadID, dirPath: path)
    }

    // MARK: - Terminal

    public func loadTerminalSnapshot(threadID: String?) async throws -> TerminalSnapshot {
        if let threadID, !threadID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            let (envID, rawThreadID) = try resolveEnvironmentAndThread(scopedOrRawThreadID: threadID)
            let params = LiveGoatCoreClientProjections.encodeJSON(["threadId": rawThreadID])
            let raw = try await performCanonicalRPC(environmentID: envID, method: "terminal_list", paramsJSON: params, clientRequestID: UUID().uuidString)
            let root = LiveGoatCoreClientProjections.parseJSONObject(raw)
            let rawSessions = (root?["terminals"] as? [[String: Any]]) ?? (root?["sessions"] as? [[String: Any]]) ?? []
            let sessions = rawSessions.compactMap { Self.projectTerminalSession($0, envID: envID, threadID: rawThreadID) }
            reconcileTerminalSessions(environmentID: envID, rawThreadID: rawThreadID, sessions: sessions)
            return TerminalSnapshot(
                revision: LiveGoatCoreClientProjections.uint64Value(root?["revision"]) ?? 1,
                activeSessionID: sessions.first?.sessionID,
                sessions: sessions
            )
        }

        // Global roster (Threads tab `Terminals` chip & list): mirror RN `subscribeGoat2TerminalMetadata`
        // by querying `terminal_list` across known threads on every connected machine, reconciled with cached sessions.
        let connectedEnvs = connectedEnvironmentIDs()
        guard !connectedEnvs.isEmpty else {
            let cached = allCachedTerminalSessions()
            return TerminalSnapshot(revision: 1, activeSessionID: cached.first?.sessionID, sessions: cached)
        }

        var targets: [(envID: String, rawThreadID: String)] = []
        var seenTargets = Set<String>()
        let cachedSessions = allCachedTerminalSessions()
        for session in cachedSessions where connectedEnvs.contains(session.environmentID) {
            let raw = HostScopedThreadID.rawThreadID(from: session.threadID)
            guard !raw.isEmpty else { continue }
            let key = "\(session.environmentID)::\(raw)"
            if seenTargets.insert(key).inserted {
                targets.append((envID: session.environmentID, rawThreadID: raw))
            }
        }
        let maxThreadsPerMachine = 50
        for envID in connectedEnvs {
            var countForEnv = 0
            for thread in frames.liveThreads(environmentID: envID) where !thread.isArchived && thread.machineID == envID {
                guard countForEnv < maxThreadsPerMachine else { break }
                let raw = HostScopedThreadID.rawThreadID(from: thread.id)
                guard !raw.isEmpty else { continue }
                let key = "\(envID)::\(raw)"
                if seenTargets.insert(key).inserted {
                    targets.append((envID: envID, rawThreadID: raw))
                    countForEnv += 1
                }
            }
        }

        let maxConcurrentRPCs = 6
        await withTaskGroup(of: (String, String, [TerminalSessionItem]?).self) { group in
            var nextIndex = 0
            func enqueueNext() {
                guard nextIndex < targets.count else { return }
                let target = targets[nextIndex]
                nextIndex += 1
                group.addTask {
                    let params = LiveGoatCoreClientProjections.encodeJSON(["threadId": target.rawThreadID])
                    guard let raw = try? await self.performCanonicalRPC(
                        environmentID: target.envID,
                        method: "terminal_list",
                        paramsJSON: params,
                        clientRequestID: UUID().uuidString,
                        timeoutMs: 3_000
                    ) else {
                        return (target.envID, target.rawThreadID, nil)
                    }
                    let root = LiveGoatCoreClientProjections.parseJSONObject(raw)
                    let rawSessions = (root?["terminals"] as? [[String: Any]]) ?? (root?["sessions"] as? [[String: Any]]) ?? []
                    let projected = rawSessions.compactMap {
                        Self.projectTerminalSession($0, envID: target.envID, threadID: target.rawThreadID)
                    }
                    return (target.envID, target.rawThreadID, projected)
                }
            }
            for _ in 0..<min(maxConcurrentRPCs, targets.count) {
                enqueueNext()
            }
            for await (envID, rawThreadID, projected) in group {
                if let projected {
                    reconcileTerminalSessions(environmentID: envID, rawThreadID: rawThreadID, sessions: projected)
                }
                enqueueNext()
            }
        }

        let connectedSet = Set(connectedEnvs)
        let merged = allCachedTerminalSessions()
            .filter { connectedSet.contains($0.environmentID) }
            .sorted { lhs, rhs in
                if lhs.environmentID != rhs.environmentID { return lhs.environmentID < rhs.environmentID }
                return lhs.sessionID < rhs.sessionID
            }
        return TerminalSnapshot(
            revision: 1,
            activeSessionID: merged.first?.sessionID,
            sessions: merged
        )
    }

    public func selectTerminalSession(sessionID: String) async throws -> TerminalSnapshot {
        let envID = try resolveEnvironmentID(explicit: cachedTerminalSession(id: sessionID)?.environmentID)
        let socketID = try requireAttachedSocket(for: envID)
        let params = LiveGoatCoreClientProjections.encodeJSON([
            "terminalId": sessionID,
            "cols": 80,
            "rows": 24,
        ])
        try? bridge.subscribeTopic(
            socketID: socketID,
            environmentID: envID,
            topic: "subscribe_terminal",
            paramsJSON: params,
            cursor: nil
        )
        let sessions = allCachedTerminalSessions()
        return TerminalSnapshot(revision: 1, activeSessionID: sessionID, sessions: sessions)
    }

    public func createTerminalSession(threadID: String?, cwd: String?, title: String?) async throws -> TerminalSessionItem {
        let (envID, rawThreadID) = try resolveEnvironmentAndThread(scopedOrRawThreadID: threadID)
        var payload: [String: Any] = [
            "threadId": rawThreadID,
            "cols": 80,
            "rows": 24,
        ]
        if let cwd, !cwd.isEmpty { payload["cwd"] = cwd }
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "terminal_open",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let obj = (root["terminal"] as? [String: Any]) ?? root
        let item = Self.projectTerminalSession(obj, envID: envID, threadID: rawThreadID)
            ?? TerminalSessionItem(
                sessionID: (obj["terminalId"] as? String) ?? UUID().uuidString,
                environmentID: envID,
                threadID: rawThreadID,
                cwd: cwd ?? ".",
                status: .running,
                metadata: TerminalMetadata(title: title ?? "Terminal", scrollbackLines: 0)
            )
        rememberTerminalSessions([item])
        notifyTerminalsChanged()
        return item
    }

    /// Fire-and-forget per `client_frame_forge_search.rs:701` (`terminal_input` has no `reqId`/response).
    public func sendTerminalInput(sessionID: String, input: String) async throws -> TerminalSessionItem {
        let existing = cachedTerminalSession(id: sessionID)
        let envID = try resolveEnvironmentID(explicit: existing?.environmentID)
        let frame = LiveGoatCoreClientProjections.encodeJSON([
            "type": "terminal_input",
            "terminalId": sessionID,
            "data": input,
        ])
        try sendFireAndForgetFrame(environmentID: envID, frameJSON: frame)
        return existing ?? TerminalSessionItem(
            sessionID: sessionID,
            environmentID: envID,
            threadID: "",
            cwd: ".",
            status: .running,
            metadata: TerminalMetadata(title: "Terminal", scrollbackLines: 0)
        )
    }

    public func clearTerminalScrollback(sessionID: String) async throws -> TerminalSessionItem {
        let existing = cachedTerminalSession(id: sessionID)
        let envID = try resolveEnvironmentID(explicit: existing?.environmentID)
        let params = LiveGoatCoreClientProjections.encodeJSON(["terminalId": sessionID])
        _ = try await performCanonicalRPC(environmentID: envID, method: "terminal_clear", paramsJSON: params, clientRequestID: UUID().uuidString)
        return existing ?? TerminalSessionItem(sessionID: sessionID, environmentID: envID, threadID: "", cwd: ".", status: .running, metadata: TerminalMetadata(title: "Terminal", scrollbackLines: 0))
    }

    public func reconnectTerminalSession(sessionID: String) async throws -> TerminalSessionItem {
        let existing = cachedTerminalSession(id: sessionID)
        let envID = try resolveEnvironmentID(explicit: existing?.environmentID)
        let params = LiveGoatCoreClientProjections.encodeJSON(["terminalId": sessionID, "cols": existing?.dimensions.cols ?? 80, "rows": existing?.dimensions.rows ?? 24])
        _ = try await performCanonicalRPC(environmentID: envID, method: "terminal_restart", paramsJSON: params, clientRequestID: UUID().uuidString)
        updateCachedTerminalStatus(environmentID: envID, sessionID: sessionID, status: .running, exitCode: nil)
        notifyTerminalsChanged()
        return cachedTerminalSession(id: sessionID) ?? existing ?? TerminalSessionItem(sessionID: sessionID, environmentID: envID, threadID: "", cwd: ".", status: .running, metadata: TerminalMetadata(title: "Terminal", scrollbackLines: 0))
    }

    public func closeTerminalSession(sessionID: String) async throws -> TerminalSnapshot {
        let existing = cachedTerminalSession(id: sessionID)
        let envID = try resolveEnvironmentID(explicit: existing?.environmentID)
        let params = LiveGoatCoreClientProjections.encodeJSON(["terminalId": sessionID])
        _ = try await performCanonicalRPC(environmentID: envID, method: "terminal_close", paramsJSON: params, clientRequestID: UUID().uuidString)
        removeCachedTerminalSession(id: sessionID)
        notifyTerminalsChanged()
        let remaining = allCachedTerminalSessions()
        return TerminalSnapshot(revision: 1, activeSessionID: remaining.first?.sessionID, sessions: remaining)
    }

    // MARK: - Pull Requests

    public func loadPullRequests(filter: PrFilter) async throws -> PrSnapshot {
        let envID = try resolveEnvironmentID(explicit: nil)
        let stateStr: String
        switch filter.state {
        case .open, .draft: stateStr = "open"
        case .closed: stateStr = "closed"
        case .merged: stateStr = "merged"
        case nil: stateStr = "all"
        }
        let params = LiveGoatCoreClientProjections.encodeJSON([
            "cwd": ".",
            "state": stateStr,
            "involvement": "all",
            "limit": 50,
        ])
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "pull_request_list",
            paramsJSON: params,
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw)
        let arr = (root?["pullRequests"] as? [[String: Any]]) ?? (root?["items"] as? [[String: Any]]) ?? []
        let items = arr.compactMap(Self.projectPrSummary)
        rememberPullRequests(items)
        return PrSnapshot(
            revision: 1,
            filter: filter,
            totalCount: items.count,
            watchedCount: items.filter(\.watched).count,
            items: items
        )
    }

    public func loadPullRequestDetail(prID: String) async throws -> PrDetailItem {
        let envID = try resolveEnvironmentID(explicit: nil)
        let prRef = pullRequestWireRef(for: prID)
        let params = LiveGoatCoreClientProjections.encodeJSON([
            "cwd": ".",
            "pullRequest": prRef,
        ])
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "pull_request_get",
            paramsJSON: params,
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let summary = Self.projectPrSummary((root["pullRequest"] as? [String: Any]) ?? root)
            ?? cachedPullRequest(id: prID)
            ?? PrSummaryItem(
                prID: prID,
                repo: (prRef["repository"] as? String) ?? "",
                number: LiveGoatCoreClientProjections.uint64Value(prRef["number"]) ?? 0,
                title: "Pull Request",
                author: "",
                state: .open,
                mergeable: .unknown,
                headRef: "",
                baseRef: "",
                headSHA: "",
                checkRollup: PrCheckRollupItem(state: .empty, total: 0, passed: 0, failed: 0, pending: 0)
            )
        return PrDetailItem(
            summary: summary,
            body: (root["body"] as? String) ?? "",
            url: root["url"] as? String,
            checks: [],
            reviewComments: []
        )
    }

    public func setPullRequestWatched(prID: String, watched: Bool) async throws -> PrSummaryItem {
        let (envID, rawThreadID) = try resolveEnvironmentAndThread(scopedOrRawThreadID: nil)
        let params = LiveGoatCoreClientProjections.encodeJSON([
            "threadId": rawThreadID,
            "pullRequest": pullRequestWireRef(for: prID),
            "watching": watched,
        ])
        _ = try await performCanonicalRPC(
            environmentID: envID,
            method: "watch_thread_pull_request",
            paramsJSON: params,
            clientRequestID: UUID().uuidString
        )
        let existing = try await loadPullRequestDetail(prID: prID).summary
        return PrSummaryItem(
            prID: existing.prID,
            repo: existing.repo,
            number: existing.number,
            title: existing.title,
            author: existing.author,
            state: existing.state,
            mergeable: existing.mergeable,
            headRef: existing.headRef,
            baseRef: existing.baseRef,
            headSHA: existing.headSHA,
            observedSeq: existing.observedSeq,
            watched: watched,
            checkRollup: existing.checkRollup
        )
    }

    public func performPullRequestAction(prID: String, action: PrActionKind) async throws -> PrDetailItem {
        let envID = try resolveEnvironmentID(explicit: nil)
        let prRef = pullRequestWireRef(for: prID)
        let method: String
        let input: [String: Any]
        switch action {
        case .merge(let mergeMethod, let headSHA):
            method = "pull_request_run_action"
            input = ["action": "merge", "mergeMethod": mergeMethod.rawValue.lowercased(), "headSha": headSHA]
        case .close(let headSHA):
            method = "pull_request_run_action"
            input = ["action": "close", "headSha": headSHA]
        case .reopen(let headSHA):
            method = "pull_request_run_action"
            input = ["action": "reopen", "headSha": headSHA]
        case .approve(let headSHA):
            method = "pull_request_submit_review"
            input = ["verdict": "approve", "body": "", "comments": [], "expectedHeadSha": headSHA]
        case .requestChanges(let body, let headSHA):
            method = "pull_request_submit_review"
            input = ["verdict": "request-changes", "body": body, "comments": [], "expectedHeadSha": headSHA]
        }
        let params = LiveGoatCoreClientProjections.encodeJSON([
            "cwd": ".",
            "pullRequest": prRef,
            "input": input,
        ])
        _ = try await performCanonicalRPC(
            environmentID: envID,
            method: method,
            paramsJSON: params,
            clientRequestID: UUID().uuidString
        )
        return try await loadPullRequestDetail(prID: prID)
    }

    // MARK: - Private M4-A Helpers

    private static func wireDiffScope(_ scope: DiffScope) -> String {
        switch scope {
        case .workingTree: return "uncommitted"
        case .staged: return "staged"
        case .branchBase: return "branch"
        }
    }

    private static func projectTerminalSession(
        _ dict: [String: Any],
        envID: String,
        threadID: String
    ) -> TerminalSessionItem? {
        guard let id = (dict["terminalId"] as? String) ?? (dict["id"] as? String), !id.isEmpty else {
            return nil
        }
        let statusRaw = (dict["status"] as? String)?.lowercased()
        let status: TerminalStatus
        if statusRaw == "error" {
            status = .error
        } else if let live = dict["live"] as? Bool {
            if !live {
                status = .exited
            } else if let statusRaw, let parsed = TerminalStatus(rawValue: statusRaw) {
                status = parsed
            } else {
                status = .running
            }
        } else if let statusRaw, let parsed = TerminalStatus(rawValue: statusRaw) {
            status = parsed
        } else {
            status = .running
        }
        return TerminalSessionItem(
            sessionID: id,
            environmentID: envID,
            threadID: (dict["threadId"] as? String) ?? threadID,
            cwd: (dict["cwd"] as? String) ?? ".",
            status: status,
            exitCode: dict["exitCode"] as? Int,
            dimensions: TerminalDimensions(
                cols: (dict["cols"] as? Int) ?? 80,
                rows: (dict["rows"] as? Int) ?? 24
            ),
            metadata: TerminalMetadata(
                title: (dict["title"] as? String) ?? "Terminal",
                scrollbackLines: (dict["scrollbackLines"] as? Int) ?? 0
            )
        )
    }

    private static func projectPrSummary(_ dict: [String: Any]) -> PrSummaryItem? {
        let number = LiveGoatCoreClientProjections.uint64Value(dict["number"]) ?? 0
        let repo = (dict["repository"] as? String) ?? (dict["repo"] as? String) ?? ""
        let id = (dict["id"] as? String) ?? (repo.isEmpty ? "pr-\(number)" : "\(repo)#\(number)")
        guard !id.isEmpty else { return nil }
        let stateRaw = ((dict["state"] as? String) ?? "open").lowercased()
        let state: PrState
        switch stateRaw {
        case "merged": state = .merged
        case "closed": state = .closed
        case "draft": state = .draft
        default: state = .open
        }
        return PrSummaryItem(
            prID: id,
            repo: repo,
            number: number,
            title: (dict["title"] as? String) ?? "PR #\(number)",
            author: (dict["author"] as? String) ?? "",
            state: state,
            mergeable: .unknown,
            headRef: (dict["headRef"] as? String) ?? "",
            baseRef: (dict["baseRef"] as? String) ?? "",
            headSHA: (dict["headSha"] as? String) ?? "",
            watched: (dict["watched"] as? Bool) ?? false,
            checkRollup: PrCheckRollupItem(state: .empty, total: 0, passed: 0, failed: 0, pending: 0)
        )
    }
}
