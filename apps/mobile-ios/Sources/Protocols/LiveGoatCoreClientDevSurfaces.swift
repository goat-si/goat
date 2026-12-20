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
        let diffObj = LiveDevSurfacesCodec.unwrapObject(raw, keys: ["diff"])
        let fromRef = (diffObj?["from"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
        let toRef = (diffObj?["to"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
        if fromRef != nil || toRef != nil {
            let refKey = "\(envID)::\(rawThreadID)::\(scope.rawValue)"
            lock.withLock { cachedDiffRefsByKey[refKey] = (from: fromRef, to: toRef) }
        }
        let filesArr = (diffObj?["files"] as? [[String: Any]]) ?? []
        var totalAdd = 0
        var totalDel = 0
        let reviewedSet = lock.withLock { reviewedDiffKeys }
        var fileMetaUpdates: [String: (changeType: String, oldPath: String)] = [:]
        let files: [DiffFileSummaryItem] = filesArr.compactMap { dict in
            guard let path = (dict["path"] as? String) ?? (dict["newPath"] as? String), !path.isEmpty else {
                return nil
            }
            let add = (dict["additions"] as? Int) ?? 0
            let del = (dict["deletions"] as? Int) ?? 0
            totalAdd += add
            totalDel += del
            let rawChangeType = (dict["changeType"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
            let statusStr = ((dict["status"] as? String) ?? rawChangeType ?? "modified").lowercased()
            let status: DiffFileStatus
            switch statusStr {
            case "added", "a", "new": status = .added
            case "deleted", "d": status = .deleted
            case "renamed", "r", "rename-pure", "rename-changed": status = .renamed
            case "binary", "b": status = .binary
            default: status = .modified
            }
            let wireChangeType: String = {
                if let rawChangeType, ["change", "rename-pure", "rename-changed", "new", "deleted"].contains(rawChangeType) {
                    return rawChangeType
                }
                switch status {
                case .added: return "new"
                case .deleted: return "deleted"
                case .renamed: return "rename-changed"
                case .modified, .binary: return "change"
                }
            }()
            let oldPath = (dict["previousPath"] as? String) ?? (dict["oldPath"] as? String)
            fileMetaUpdates["\(envID)::\(rawThreadID)::\(scope.rawValue)::\(path)"] = (
                changeType: wireChangeType,
                oldPath: oldPath ?? path
            )
            let isBinary = (dict["binary"] as? Bool) ?? (dict["isBinary"] as? Bool) ?? (status == .binary)
            let reviewKey = "\(envID)::\(scope.rawValue)::\(path)"
            let reviewed = (dict["reviewed"] as? Bool) ?? reviewedSet.contains(reviewKey)
            return DiffFileSummaryItem(
                path: path,
                oldPath: oldPath,
                status: status,
                additions: add,
                deletions: del,
                isBinary: isBinary,
                isTruncated: (dict["isTruncated"] as? Bool) ?? false,
                reviewed: reviewed,
                syntaxHint: (dict["syntaxHint"] as? String) ?? URL(fileURLWithPath: path).pathExtension
            )
        }
        if !fileMetaUpdates.isEmpty {
            lock.withLock {
                for (key, value) in fileMetaUpdates {
                    cachedDiffFileMetaByKey[key] = value
                }
            }
        }
        let totalsObj = diffObj?["totals"] as? [String: Any]
        return DiffSnapshot(
            scope: scope,
            revision: LiveGoatCoreClientProjections.uint64Value(diffObj?["revision"]) ?? 1,
            totalFiles: (totalsObj?["count"] as? Int) ?? files.count,
            reviewedFiles: files.filter(\.reviewed).count,
            totalAdditions: (totalsObj?["additions"] as? Int) ?? totalAdd,
            totalDeletions: (totalsObj?["deletions"] as? Int) ?? totalDel,
            files: files
        )
    }

    public func loadDiffFile(threadID: String?, scope: DiffScope, path: String) async throws -> DiffFileDetail {
        let (envID, rawThreadID) = try resolveEnvironmentAndThread(scopedOrRawThreadID: threadID)
        let refKey = "\(envID)::\(rawThreadID)::\(scope.rawValue)"
        let fileMetaKey = "\(refKey)::\(path)"
        let (cachedRefs, cachedFileMeta) = lock.withLock {
            (cachedDiffRefsByKey[refKey], cachedDiffFileMetaByKey[fileMetaKey])
        }
        let fromRef = cachedRefs?.from ?? (scope == .branchBase ? "merge-base" : (scope == .staged ? "HEAD" : "INDEX"))
        let toRef = cachedRefs?.to ?? (scope == .staged ? "INDEX" : "WORKTREE")
        let params = LiveGoatCoreClientProjections.encodeJSON([
            "threadId": rawThreadID,
            "from": fromRef,
            "to": toRef,
            "oldPath": cachedFileMeta?.oldPath ?? path,
            "newPath": path,
            "changeType": cachedFileMeta?.changeType ?? "change",
        ])
        let raw = try await performCanonicalRPC(environmentID: envID, method: "vcs_diff_file_contents", paramsJSON: params)
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw)
        let contentsObj = LiveDevSurfacesCodec.unwrapObject(raw, keys: ["contents"])
        let hunksArr = (contentsObj?["hunks"] as? [[String: Any]]) ?? (root?["hunks"] as? [[String: Any]])
        let hunks: [DiffHunkItem]
        if let hunksArr, !hunksArr.isEmpty {
            hunks = hunksArr.enumerated().map { idx, hunk in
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
        } else if let oldText = contentsObj?["oldContents"] as? String,
                  let newText = contentsObj?["newContents"] as? String {
            hunks = LiveDevSurfacesCodec.buildUnifiedHunks(oldContents: oldText, newContents: newText)
        } else {
            hunks = []
        }
        let summary = DiffFileSummaryItem(
            path: path,
            status: .modified,
            additions: hunks.flatMap(\.lines).filter { $0.kind == .addition }.count,
            deletions: hunks.flatMap(\.lines).filter { $0.kind == .deletion }.count,
            isBinary: (contentsObj?["isBinary"] as? Bool) ?? (root?["isBinary"] as? Bool) ?? false,
            isTruncated: (contentsObj?["truncated"] as? Bool) ?? (root?["truncated"] as? Bool) ?? false
        )
        return DiffFileDetail(
            summary: summary,
            truncationReason: (contentsObj?["truncationReason"] as? String) ?? (root?["truncationReason"] as? String),
            hunks: hunks
        )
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
        let (envID, rawThreadID) = try resolveEnvironmentAndThread(scopedOrRawThreadID: threadID)
        let scope = FilesScope(environmentId: envID, threadId: rawThreadID.isEmpty ? nil : HostScopedThreadID.format(environmentID: envID, threadID: rawThreadID))
        return try await loadFilesSnapshot(scope: scope, dirPath: dirPath)
    }

    public func setDirectoryExpanded(threadID: String?, dirPath: String, expanded: Bool) async throws -> FilesSnapshot {
        let (envID, rawThreadID) = try resolveEnvironmentAndThread(scopedOrRawThreadID: threadID)
        let scope = FilesScope(environmentId: envID, threadId: rawThreadID.isEmpty ? nil : HostScopedThreadID.format(environmentID: envID, threadID: rawThreadID))
        return try await setDirectoryExpanded(scope: scope, dirPath: dirPath, expanded: expanded)
    }

    public func loadFilePreview(
        threadID: String?,
        path: String,
        startLine: Int,
        endLine: Int
    ) async throws -> FilePreviewResult {
        let (envID, rawThreadID) = try resolveEnvironmentAndThread(scopedOrRawThreadID: threadID)
        let cwd = (!rawThreadID.isEmpty ? frames.threadCardMetadata(environmentID: envID, rawThreadID: rawThreadID)?.workspaceRoot : nil)
            .flatMap { $0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? nil : $0 } ?? "."
        var payload: [String: Any] = ["cwd": cwd, "relativePath": path]
        if !rawThreadID.isEmpty { payload["threadId"] = rawThreadID }
        let params = LiveGoatCoreClientProjections.encodeJSON(payload)
        let raw = try await performCanonicalRPC(environmentID: envID, method: "workspace_read_file", paramsJSON: params, clientRequestID: UUID().uuidString)
        let fileObj = LiveDevSurfacesCodec.unwrapObject(raw, keys: ["workspaceFile"])
        let content = (fileObj?["contents"] as? String)
            ?? (fileObj?["content"] as? String)
            ?? (fileObj?["text"] as? String)
            ?? ""
        let textFormatEncoding = ((fileObj?["textFormat"] as? [String: Any])?["encoding"] as? String)?.lowercased()
        let isBinary = (fileObj?["isBinary"] as? Bool) ?? (textFormatEncoding == "unsupported")
        let totalBytes = LiveGoatCoreClientProjections.uint64Value(fileObj?["byteLength"])
            ?? LiveGoatCoreClientProjections.uint64Value(fileObj?["totalBytes"])
            ?? UInt64(content.utf8.count)
        let serverTruncated = (fileObj?["truncated"] as? Bool) ?? false
        let allLines = content.isEmpty ? [] : content.components(separatedBy: "\n")
        let lower = max(1, startLine)
        let upper = allLines.isEmpty ? 0 : min(allLines.count, max(lower, endLine))
        let sliced: [FileLineItem] = isBinary || allLines.isEmpty || lower > upper ? [] : (lower...upper).map { idx in
            FileLineItem(lineNumber: idx, text: allLines[idx - 1])
        }
        let meta = FilePreviewMetaItem(
            path: path,
            totalBytes: totalBytes,
            totalLines: allLines.count,
            isBinary: isBinary,
            truncated: serverTruncated || upper < allLines.count
        )
        let slice = isBinary ? nil : FileLineSliceItem(
            path: path,
            startLine: lower,
            endLine: upper,
            totalLines: allLines.count,
            isBinary: false,
            hasMore: serverTruncated || upper < allLines.count,
            lines: sliced
        )
        return FilePreviewResult(meta: meta, slice: slice, syntaxHint: URL(fileURLWithPath: path).pathExtension)
    }

    public func searchFiles(threadID: String?, query: String, limit: Int) async throws -> [FileSearchMatchItem] {
        let (envID, _) = try resolveEnvironmentAndThread(scopedOrRawThreadID: threadID)
        let params = LiveGoatCoreClientProjections.encodeJSON(["input": ["cwd": ".", "query": query, "limit": max(1, limit)]])
        let raw = try await performCanonicalRPC(environmentID: envID, method: "workspace_search_entries", paramsJSON: params, clientRequestID: UUID().uuidString)
        let container = LiveDevSurfacesCodec.unwrapObject(raw, keys: ["workspaceSearchEntries"])
        let matches = (container?["entries"] as? [[String: Any]]) ?? (container?["matches"] as? [[String: Any]]) ?? []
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
        let (envID, rawThreadID) = try resolveEnvironmentAndThread(scopedOrRawThreadID: threadID)
        let scope = FilesScope(environmentId: envID, threadId: rawThreadID.isEmpty ? nil : HostScopedThreadID.format(environmentID: envID, threadID: rawThreadID))
        return try await invalidateFilePath(scope: scope, path: path)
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

        // Global roster (Threads tab `Terminals` chip & list): strictly bounded + single-flight + cooldown
        // so connecting 19+ machines never floods `rpc_pending_requests` with hundreds of `terminal_list` RPCs.
        let connectedEnvs = connectedEnvironmentIDs()
        guard !connectedEnvs.isEmpty else {
            let cached = allCachedTerminalSessions()
            return TerminalSnapshot(revision: 1, activeSessionID: cached.first?.sessionID, sessions: cached)
        }

        let now = Date()
        let shouldScan: Bool = lock.withLock {
            if terminalRosterScanInFlight { return false }
            if let last = terminalRosterLastScanAt, now.timeIntervalSince(last) < 15.0 {
                return false
            }
            terminalRosterScanInFlight = true
            terminalRosterLastScanAt = now
            return true
        }
        guard shouldScan else {
            let connectedSet = Set(connectedEnvs)
            let cached = allCachedTerminalSessions().filter { connectedSet.contains($0.environmentID) }
            return TerminalSnapshot(revision: 1, activeSessionID: cached.first?.sessionID, sessions: cached)
        }
        defer {
            lock.withLock { terminalRosterScanInFlight = false }
        }

        var targets: [(envID: String, rawThreadID: String)] = []
        var seenTargets = Set<String>()
        let maxTotalTargets = 12
        let cachedSessions = allCachedTerminalSessions()
        for session in cachedSessions where connectedEnvs.contains(session.environmentID) {
            guard targets.count < maxTotalTargets else { break }
            let raw = HostScopedThreadID.rawThreadID(from: session.threadID)
            guard !raw.isEmpty else { continue }
            let key = "\(session.environmentID)::\(raw)"
            if seenTargets.insert(key).inserted {
                targets.append((envID: session.environmentID, rawThreadID: raw))
            }
        }
        let activeEnv = lock.withLock { activeMachineID }
        let orderedEnvs: [String] = if let activeEnv, connectedEnvs.contains(activeEnv) {
            [activeEnv] + connectedEnvs.filter { $0 != activeEnv }
        } else {
            connectedEnvs
        }
        for envID in orderedEnvs {
            guard targets.count < maxTotalTargets else { break }
            let capForEnv = (envID == activeEnv) ? 4 : 1
            var countForEnv = 0
            let envThreads = frames.liveThreads(environmentID: envID)
                .filter { !$0.isArchived && $0.machineID == envID }
                .sorted { lhs, rhs in
                    if lhs.runState == .running, rhs.runState != .running { return true }
                    if lhs.runState != .running, rhs.runState == .running { return false }
                    return (lhs.updatedAt ?? .distantPast) > (rhs.updatedAt ?? .distantPast)
                }
            for thread in envThreads {
                guard countForEnv < capForEnv, targets.count < maxTotalTargets else { break }
                let raw = HostScopedThreadID.rawThreadID(from: thread.id)
                guard !raw.isEmpty else { continue }
                let key = "\(envID)::\(raw)"
                if seenTargets.insert(key).inserted {
                    targets.append((envID: envID, rawThreadID: raw))
                    countForEnv += 1
                }
            }
        }

        let maxConcurrentRPCs = 2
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
