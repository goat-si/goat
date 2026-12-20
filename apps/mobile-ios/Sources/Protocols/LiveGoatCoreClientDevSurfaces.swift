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
        let (envID, rawThreadID) = try resolveEnvironmentAndThread(scopedOrRawThreadID: threadID)
        let nextState = toggleReviewedDiffFileState(key: "\(envID)::\(scope.rawValue)::\(path)")
        if let prRef = firstKnownPullRequestRef(),
           let prNum = LiveGoatCoreClientProjections.uint64Value(prRef["number"]), prNum > 0,
           let cwd = try? resolveAbsoluteWorkspaceCwd(environmentID: envID, rawThreadID: rawThreadID.isEmpty ? nil : rawThreadID) {
            let params = LiveGoatCoreClientProjections.encodeJSON(["cwd": cwd, "pullRequest": prRef, "input": ["path": path, "viewed": nextState]])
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
        let cwd = try resolveAbsoluteWorkspaceCwd(environmentID: envID, rawThreadID: rawThreadID.isEmpty ? nil : rawThreadID)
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
        let (envID, rawThreadID) = try resolveEnvironmentAndThread(scopedOrRawThreadID: threadID)
        let cwd = try resolveAbsoluteWorkspaceCwd(environmentID: envID, rawThreadID: rawThreadID.isEmpty ? nil : rawThreadID)
        let params = LiveGoatCoreClientProjections.encodeJSON(["input": ["cwd": cwd, "query": query, "limit": max(1, limit)]])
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
            let target = try resolveTerminalRouteTarget(
                explicitEnvironmentID: nil,
                scopedOrRawThreadID: threadID
            )
            var payload: [String: Any] = ["threadId": target.wireThreadID]
            if let remoteMachine = target.remoteMachine {
                payload["machine"] = remoteMachine.wireObject
            }
            let params = LiveGoatCoreClientProjections.encodeJSON(payload)
            let raw = try await performCanonicalRPC(
                environmentID: target.transportEnvironmentID,
                method: "terminal_list",
                paramsJSON: params,
                clientRequestID: UUID().uuidString
            )
            let root = LiveGoatCoreClientProjections.parseJSONObject(raw)
            let rawSessions = (root?["terminals"] as? [[String: Any]]) ?? (root?["sessions"] as? [[String: Any]]) ?? []
            let stored = rawSessions.compactMap { projectStoredTerminalSession($0, target: target) }
            frames.botSettings.terminalSessions.reconcile(
                transportEnvironmentID: target.transportEnvironmentID,
                remoteNodeID: target.remoteMachine?.nodeID,
                wireThreadID: target.wireThreadID,
                entries: stored
            )
            let sessions = stored.map(\.item)
            reconcileTerminalSessions(
                environmentID: target.transportEnvironmentID,
                rawThreadID: target.fullThreadID,
                sessions: sessions
            )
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
            let pairedSet = lock.withLock { Set(pairedMachines.keys) }
            let cached = frames.botSettings.terminalSessions.allItems()
                .filter { pairedSet.contains($0.environmentID) }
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
            let cached = frames.botSettings.terminalSessions.allItems()
                .filter { connectedSet.contains($0.environmentID) }
                .sorted { lhs, rhs in
                    if lhs.environmentID != rhs.environmentID { return lhs.environmentID < rhs.environmentID }
                    return lhs.sessionID < rhs.sessionID
                }
            return TerminalSnapshot(revision: 1, activeSessionID: cached.first?.sessionID, sessions: cached)
        }
        defer {
            lock.withLock { terminalRosterScanInFlight = false }
        }

        var targets: [LiveTerminalRouteTarget] = []
        var seenTargets = Set<String>()
        let maxTotalTargets = 12
        let storedEntries = frames.botSettings.terminalSessions.allEntries()
        for entry in storedEntries where connectedEnvs.contains(entry.transportEnvironmentID) {
            guard targets.count < maxTotalTargets else { break }
            guard !entry.wireThreadID.isEmpty else { continue }
            let key = "\(entry.transportEnvironmentID)::\(entry.remoteMachine?.nodeID ?? "")::\(entry.wireThreadID)"
            if seenTargets.insert(key).inserted {
                targets.append(LiveTerminalRouteTarget(
                    transportEnvironmentID: entry.transportEnvironmentID,
                    wireThreadID: entry.wireThreadID,
                    fullThreadID: entry.fullThreadID,
                    remoteMachine: entry.remoteMachine
                ))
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
                guard let resolved = try? resolveTerminalRouteTarget(
                    explicitEnvironmentID: envID,
                    scopedOrRawThreadID: thread.id
                ), !resolved.wireThreadID.isEmpty else { continue }
                let key = "\(resolved.transportEnvironmentID)::\(resolved.remoteMachine?.nodeID ?? "")::\(resolved.wireThreadID)"
                if seenTargets.insert(key).inserted {
                    targets.append(resolved)
                    countForEnv += 1
                }
            }
        }

        let maxConcurrentRPCs = 2
        await withTaskGroup(of: (LiveTerminalRouteTarget, [LiveStoredTerminalSession]?).self) { group in
            var nextIndex = 0
            func enqueueNext() {
                guard nextIndex < targets.count else { return }
                let target = targets[nextIndex]
                nextIndex += 1
                group.addTask {
                    var payload: [String: Any] = ["threadId": target.wireThreadID]
                    if let remoteMachine = target.remoteMachine {
                        payload["machine"] = remoteMachine.wireObject
                    }
                    let params = LiveGoatCoreClientProjections.encodeJSON(payload)
                    guard let raw = try? await self.performCanonicalRPC(
                        environmentID: target.transportEnvironmentID,
                        method: "terminal_list",
                        paramsJSON: params,
                        clientRequestID: UUID().uuidString,
                        timeoutMs: 3_000
                    ) else {
                        return (target, nil)
                    }
                    let root = LiveGoatCoreClientProjections.parseJSONObject(raw)
                    let rawSessions = (root?["terminals"] as? [[String: Any]]) ?? (root?["sessions"] as? [[String: Any]]) ?? []
                    let projected = rawSessions.compactMap {
                        self.projectStoredTerminalSession($0, target: target)
                    }
                    return (target, projected)
                }
            }
            for _ in 0..<min(maxConcurrentRPCs, targets.count) {
                enqueueNext()
            }
            for await (target, projected) in group {
                if let projected {
                    frames.botSettings.terminalSessions.reconcile(
                        transportEnvironmentID: target.transportEnvironmentID,
                        remoteNodeID: target.remoteMachine?.nodeID,
                        wireThreadID: target.wireThreadID,
                        entries: projected
                    )
                    reconcileTerminalSessions(
                        environmentID: target.transportEnvironmentID,
                        rawThreadID: target.fullThreadID,
                        sessions: projected.map(\.item)
                    )
                }
                enqueueNext()
            }
        }

        let connectedSet = Set(connectedEnvs)
        let merged = frames.botSettings.terminalSessions.allItems()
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
        let target = try resolveStoredTerminalTarget(sessionID: sessionID)
        let envID = target.transportEnvironmentID
        let socketID = try requireAttachedSocket(for: envID)
        var paramsObj: [String: Any] = [
            "terminalId": target.rawTerminalID,
            "cols": target.existing?.item.dimensions.cols ?? 80,
            "rows": target.existing?.item.dimensions.rows ?? 24,
        ]
        if let wireThreadID = target.wireThreadID, !wireThreadID.isEmpty {
            paramsObj["threadId"] = wireThreadID
        }
        if let remoteMachine = target.remoteMachine {
            paramsObj["machine"] = remoteMachine.wireObject
        }
        try? bridge.subscribeTopic(
            socketID: socketID,
            environmentID: envID,
            topic: "subscribe_terminal",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(paramsObj),
            cursor: nil
        )
        let sessions = frames.botSettings.terminalSessions.allItems()
        return TerminalSnapshot(
            revision: 1,
            activeSessionID: target.existing?.item.sessionID ?? sessionID,
            sessions: sessions.isEmpty ? allCachedTerminalSessions() : sessions
        )
    }

    public func createTerminalSession(threadID: String?, cwd: String?, title: String?) async throws -> TerminalSessionItem {
        let target = try resolveTerminalRouteTarget(
            explicitEnvironmentID: nil,
            scopedOrRawThreadID: threadID
        )
        var payload: [String: Any] = [
            "threadId": target.wireThreadID,
            "cols": 80,
            "rows": 24,
        ]
        if let cwd, !cwd.isEmpty { payload["cwd"] = cwd }
        if let remoteMachine = target.remoteMachine {
            payload["machine"] = remoteMachine.wireObject
        }
        let raw = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "terminal_open",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let obj = (root["terminal"] as? [String: Any]) ?? root
        guard let stored = projectStoredTerminalSession(
            obj,
            target: target,
            fallbackID: UUID().uuidString,
            fallbackCwd: cwd,
            fallbackTitle: title ?? "Terminal"
        ) else {
            throw GoatCoreError.rpcFailure(message: "Host did not return a terminal summary.")
        }
        frames.botSettings.terminalSessions.upsert(stored)
        rememberTerminalSessions([stored.item])
        notifyTerminalsChanged()
        return stored.item
    }

    /// Fire-and-forget per `client_frame_forge_search.rs:701` (`terminal_input` has no `reqId`/response).
    /// Splits large pastes into bounded `<= 65,536` UTF-16 code unit frames (`limits.rs:251`, P2-8).
    public func sendTerminalInput(sessionID: String, input: String) async throws -> TerminalSessionItem {
        let target = try resolveStoredTerminalTarget(sessionID: sessionID)
        let chunks = LiveTerminalSessionID.splitInputUTF16(input)
        for chunk in chunks {
            var frameObj: [String: Any] = [
                "type": "terminal_input",
                "terminalId": target.rawTerminalID,
                "data": chunk,
            ]
            if let wireThreadID = target.wireThreadID, !wireThreadID.isEmpty {
                frameObj["threadId"] = wireThreadID
            }
            if let remoteMachine = target.remoteMachine {
                frameObj["machine"] = remoteMachine.wireObject
            }
            try sendFireAndForgetFrame(
                environmentID: target.transportEnvironmentID,
                frameJSON: LiveGoatCoreClientProjections.encodeJSON(frameObj)
            )
        }
        return target.existing?.item ?? TerminalSessionItem(
            sessionID: sessionID,
            environmentID: target.transportEnvironmentID,
            threadID: target.fullThreadID,
            cwd: ".",
            status: .running,
            metadata: TerminalMetadata(title: "Terminal", scrollbackLines: 0)
        )
    }

    public func clearTerminalScrollback(sessionID: String) async throws -> TerminalSessionItem {
        let target = try resolveStoredTerminalTarget(sessionID: sessionID)
        var payload: [String: Any] = ["terminalId": target.rawTerminalID]
        if let wireThreadID = target.wireThreadID, !wireThreadID.isEmpty {
            payload["threadId"] = wireThreadID
        }
        if let remoteMachine = target.remoteMachine {
            payload["machine"] = remoteMachine.wireObject
        }
        _ = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "terminal_clear",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        return target.existing?.item ?? TerminalSessionItem(
            sessionID: sessionID,
            environmentID: target.transportEnvironmentID,
            threadID: target.fullThreadID,
            cwd: ".",
            status: .running,
            metadata: TerminalMetadata(title: "Terminal", scrollbackLines: 0)
        )
    }

    public func reconnectTerminalSession(sessionID: String) async throws -> TerminalSessionItem {
        let target = try resolveStoredTerminalTarget(sessionID: sessionID)
        let existingItem = target.existing?.item
        var payload: [String: Any] = [
            "terminalId": target.rawTerminalID,
            "cols": existingItem?.dimensions.cols ?? 80,
            "rows": existingItem?.dimensions.rows ?? 24,
        ]
        if let wireThreadID = target.wireThreadID, !wireThreadID.isEmpty {
            payload["threadId"] = wireThreadID
        }
        if let remoteMachine = target.remoteMachine {
            payload["machine"] = remoteMachine.wireObject
        }
        let raw = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "terminal_restart",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        // P0-14: `herdr-core` never reuses a terminal ID; `terminal_restart` returns a brand new
        // `CommandValue.terminal` (`client_frame_threads_git.rs:502-506`, `terminalMethods.ts:731-759`).
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let termObj = (root["terminal"] as? [String: Any]) ?? root
        let routeTarget = LiveTerminalRouteTarget(
            transportEnvironmentID: target.transportEnvironmentID,
            wireThreadID: target.wireThreadID ?? "",
            fullThreadID: target.fullThreadID,
            remoteMachine: target.remoteMachine
        )
        let nextGen = (existingItem?.reconnectGeneration ?? 1) &+ 1
        guard let restartedStored = projectStoredTerminalSession(
            termObj,
            target: routeTarget,
            fallbackID: nil,
            fallbackCwd: existingItem?.cwd,
            fallbackTitle: existingItem?.metadata.title,
            reconnectGeneration: nextGen
        ) else {
            throw GoatCoreError.rpcFailure(message: "Host did not return a restarted terminal summary.")
        }

        // Forget cursors for both the old and newly-created terminal IDs.
        frames.botSettings.terminalOutput.forgetCursor(
            environmentID: target.transportEnvironmentID,
            remoteNodeID: target.remoteMachine?.nodeID,
            rawTerminalID: target.rawTerminalID
        )
        frames.botSettings.terminalOutput.forgetCursor(
            environmentID: target.transportEnvironmentID,
            remoteNodeID: target.remoteMachine?.nodeID,
            rawTerminalID: restartedStored.rawTerminalID
        )

        if let oldStored = target.existing {
            frames.botSettings.terminalSessions.replace(
                oldCompositeKey: oldStored.compositeKey,
                with: restartedStored
            )
            removeCachedTerminalSession(id: oldStored.item.sessionID)
        } else {
            frames.botSettings.terminalSessions.upsert(restartedStored)
            removeCachedTerminalSession(id: sessionID)
        }
        rememberTerminalSessions([restartedStored.item])
        notifyTerminalsChanged()
        return restartedStored.item
    }

    public func closeTerminalSession(sessionID: String) async throws -> TerminalSnapshot {
        let target = try resolveStoredTerminalTarget(sessionID: sessionID)
        var payload: [String: Any] = ["terminalId": target.rawTerminalID]
        if let wireThreadID = target.wireThreadID, !wireThreadID.isEmpty {
            payload["threadId"] = wireThreadID
        }
        if let remoteMachine = target.remoteMachine {
            payload["machine"] = remoteMachine.wireObject
        }
        _ = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "terminal_close",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        let oldKey = target.existing?.compositeKey ?? LiveTerminalSessionID.compositeKey(
            environmentID: target.transportEnvironmentID,
            remoteNodeID: target.remoteMachine?.nodeID,
            rawTerminalID: target.rawTerminalID
        )
        frames.botSettings.terminalSessions.remove(compositeKey: oldKey)
        frames.botSettings.terminalOutput.forgetCursor(
            environmentID: target.transportEnvironmentID,
            remoteNodeID: target.remoteMachine?.nodeID,
            rawTerminalID: target.rawTerminalID
        )
        removeCachedTerminalSession(id: target.existing?.item.sessionID ?? sessionID)
        notifyTerminalsChanged()
        let remaining = frames.botSettings.terminalSessions.allItems()
        return TerminalSnapshot(revision: 1, activeSessionID: remaining.first?.sessionID, sessions: remaining)
    }

    // MARK: - Pull Requests

    public func loadPullRequests(filter: PrFilter) async throws -> PrSnapshot {
        let envID = try resolveEnvironmentID(explicit: nil)
        let cwd = try resolveAbsoluteWorkspaceCwd(environmentID: envID, rawThreadID: nil)
        let stateStr: String
        switch filter.state {
        case .open, .draft: stateStr = "open"
        case .closed: stateStr = "closed"
        case .merged: stateStr = "merged"
        case nil: stateStr = "all"
        }
        let params = LiveGoatCoreClientProjections.encodeJSON([
            "cwd": cwd,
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
        // Rust `CommandValue::PullRequestList` wraps under `"pullRequestList"` (`P0-24`).
        let prListObj = root?["pullRequestList"] as? [String: Any]
        let arr = (prListObj?["pullRequests"] as? [[String: Any]])
            ?? (prListObj?["items"] as? [[String: Any]])
            ?? (root?["pullRequests"] as? [[String: Any]])
            ?? (root?["items"] as? [[String: Any]])
            ?? []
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
        let cwd = try resolveAbsoluteWorkspaceCwd(environmentID: envID, rawThreadID: nil)
        let prRef = try requireValidPullRequestWireRef(for: prID)
        let params = LiveGoatCoreClientProjections.encodeJSON([
            "cwd": cwd,
            "pullRequest": prRef,
        ])
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "pull_request_get",
            paramsJSON: params,
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        // Rust `CommandValue::PullRequestDetail` wraps under `"pullRequestDetail"`, with
        // `PullRequestDetail.summary: PullRequestSummary` (`crates/goat2-contracts/src/forge.rs:380-413`).
        let detailObj = (root["pullRequestDetail"] as? [String: Any]) ?? root
        let summaryObj = (detailObj["summary"] as? [String: Any])
            ?? (detailObj["pullRequest"] as? [String: Any])
            ?? detailObj
        let summary = Self.projectPrSummary(summaryObj)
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
            body: (detailObj["body"] as? String) ?? (summaryObj["body"] as? String) ?? "",
            url: (detailObj["url"] as? String) ?? (summaryObj["url"] as? String),
            checks: [],
            reviewComments: []
        )
    }

    public func setPullRequestWatched(prID: String, watched: Bool) async throws -> PrSummaryItem {
        let (envID, rawThreadID) = try resolveEnvironmentAndThread(scopedOrRawThreadID: nil)
        let prRef = try requireValidPullRequestWireRef(for: prID)
        let params = LiveGoatCoreClientProjections.encodeJSON([
            "threadId": rawThreadID,
            "pullRequest": prRef,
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
        let cwd = try resolveAbsoluteWorkspaceCwd(environmentID: envID, rawThreadID: nil)
        let prRef = try requireValidPullRequestWireRef(for: prID)
        let method: String
        let input: [String: Any]
        switch action {
        case .merge(let mergeMethod, let headSHA):
            method = "pull_request_run_action"
            let wireMergeMethod = mergeMethod.rawValue == "fastForward" ? "fast-forward" : mergeMethod.rawValue.lowercased()
            input = ["action": "merge", "mergeMethod": wireMergeMethod, "headSha": headSHA]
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
            "cwd": cwd,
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

    /// Resolves a canonical absolute workspace root for the given environment/thread (`P0-24`).
    /// Rust `forge/ws.rs` and `files/paths.rs` reject relative paths like `"."` with `RootNotAbsolute`.
    private func resolveAbsoluteWorkspaceCwd(environmentID envID: String, rawThreadID: String?) throws -> String {
        func isAbsolutePath(_ candidate: String?) -> String? {
            guard let trimmed = candidate?.trimmingCharacters(in: .whitespacesAndNewlines),
                  !trimmed.isEmpty, trimmed != "." else { return nil }
            if trimmed.hasPrefix("/") { return trimmed }
            if trimmed.count >= 3 {
                let chars = Array(trimmed)
                if chars[0].isLetter && chars[1] == ":" && (chars[2] == "\\" || chars[2] == "/") {
                    return trimmed
                }
            }
            return nil
        }
        if let rawThreadID, !rawThreadID.isEmpty {
            if let root = isAbsolutePath(frames.threadCardMetadata(environmentID: envID, rawThreadID: rawThreadID)?.workspaceRoot) {
                return root
            }
            let scoped = HostScopedThreadID.format(environmentID: envID, threadID: rawThreadID)
            if let thread = frames.liveThreads(environmentID: envID).first(where: { $0.id == scoped }) {
                if let root = isAbsolutePath(thread.projectWorkspaceRoot) { return root }
                if !thread.projectID.isEmpty,
                   let proj = frames.catalog.liveProjects(environmentID: envID).first(where: { $0.id == thread.projectID }),
                   let root = isAbsolutePath(proj.workspaceRoot) {
                    return root
                }
            }
        }
        if let projRoot = frames.catalog.liveProjects(environmentID: envID).compactMap({ isAbsolutePath($0.workspaceRoot) }).first {
            return projRoot
        }
        if let threadRoot = frames.liveThreads(environmentID: envID).compactMap({ isAbsolutePath($0.projectWorkspaceRoot) }).first {
            return threadRoot
        }
        throw GoatCoreError.rpcFailure(message: "No absolute workspace folder is available on this computer.")
    }

    /// Validates that a pull-request wire ref carries a non-empty repository and positive PR number (`P0-24`).
    private func requireValidPullRequestWireRef(for prID: String) throws -> [String: Any] {
        let ref = pullRequestWireRef(for: prID)
        let repo = (ref["repository"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let number = LiveGoatCoreClientProjections.uint64Value(ref["number"]) ?? 0
        guard !repo.isEmpty, number > 0 else {
            throw GoatCoreError.rpcFailure(message: "Invalid pull request reference '\(prID)'.")
        }
        return ref
    }

    private static func wireDiffScope(_ scope: DiffScope) -> String {
        switch scope {
        case .workingTree: return "uncommitted"
        case .staged: return "staged"
        case .branchBase: return "branch"
        }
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
