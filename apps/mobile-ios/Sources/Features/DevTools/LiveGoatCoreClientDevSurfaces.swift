import Foundation

/// M4-A Developer Surface implementations (`Diff`, `Files`, `Terminal`, `Pull Requests`)
/// for `LiveGoatCoreClient`, aligned strictly with `crates/goat2-contracts` closed `ClientFrame` schemas.
extension LiveGoatCoreClient {
    // MARK: - Remote Peer Route Resolution

    struct DevSurfaceThreadRoute: Sendable {
        let transportEnvID: String
        let logicalEnvID: String
        let rawThreadID: String
        let remoteMachine: RemoteMachineWireTarget?
    }

    func resolveDevSurfaceThreadRoute(
        scopedOrRawThreadID: String?,
        explicitEnvironmentID: String? = nil
    ) throws -> DevSurfaceThreadRoute {
        let trimmedThread = scopedOrRawThreadID?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let trimmedExplicit = explicitEnvironmentID?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        if !trimmedThread.isEmpty {
            let parsedEnv = HostScopedThreadID.environmentID(from: trimmedThread)
            let candidateEnv = trimmedExplicit.isEmpty ? parsedEnv : trimmedExplicit
            let resolved = try resolveTerminalRouteTarget(
                explicitEnvironmentID: candidateEnv,
                scopedOrRawThreadID: trimmedThread
            )
            let logicalEnv = resolved.remoteMachine?.nodeID ?? resolved.transportEnvironmentID
            let raw = resolved.wireThreadID.isEmpty ? HostScopedThreadID.rawThreadID(from: trimmedThread) : resolved.wireThreadID
            return DevSurfaceThreadRoute(
                transportEnvID: resolved.transportEnvironmentID,
                logicalEnvID: logicalEnv,
                rawThreadID: raw,
                remoteMachine: resolved.remoteMachine
            )
        }
        let panel = try resolveActivePanelTransport(explicitEnvironmentID: trimmedExplicit.isEmpty ? nil : trimmedExplicit)
        return DevSurfaceThreadRoute(
            transportEnvID: panel.transportEnvironmentID,
            logicalEnvID: panel.logicalEnvironmentID,
            rawThreadID: "",
            remoteMachine: panel.remoteMachine
        )
    }

    func resolveActivePanelTransport(explicitEnvironmentID: String? = nil) throws -> PanelTransportContext {
        if let explicit = explicitEnvironmentID?.trimmingCharacters(in: .whitespacesAndNewlines), !explicit.isEmpty {
            return try resolvePanelTransport(for: explicit)
        }
        let (active, isPaired, connected) = lock.withLock {
            let act = activeMachineID?.trimmingCharacters(in: .whitespacesAndNewlines)
            return (act, act.map { pairedMachines[$0] != nil } ?? false, Set(socketIDByEnv.keys))
        }
        if let active, !active.isEmpty {
            if isPaired || frames.catalog.fleetPeer(nodeID: active, connectedTransports: connected) != nil {
                return try resolvePanelTransport(for: active)
            }
        }
        return try resolvePanelTransport(for: nil)
    }

    // MARK: - Diff Viewer

    public func loadDiffSnapshot(threadID: String?, scope: DiffScope) async throws -> DiffSnapshot {
        let route = try resolveDevSurfaceThreadRoute(scopedOrRawThreadID: threadID)
        let envID = route.logicalEnvID
        let rawThreadID = route.rawThreadID
        var payload: [String: Any] = [
            "threadId": rawThreadID,
            "scope": Self.wireDiffScope(scope),
        ]
        if let remote = route.remoteMachine { payload["machine"] = remote.wireObject }
        let params = LiveGoatCoreClientProjections.encodeJSON(payload)
        let raw = try await performCanonicalRPC(environmentID: route.transportEnvID, method: "vcs_diff", paramsJSON: params)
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
        let route = try resolveDevSurfaceThreadRoute(scopedOrRawThreadID: threadID)
        let envID = route.logicalEnvID
        let rawThreadID = route.rawThreadID
        let refKey = "\(envID)::\(rawThreadID)::\(scope.rawValue)"
        let fileMetaKey = "\(refKey)::\(path)"
        let (cachedRefs, cachedFileMeta) = lock.withLock {
            (cachedDiffRefsByKey[refKey], cachedDiffFileMetaByKey[fileMetaKey])
        }
        let fromRef = cachedRefs?.from ?? (scope == .branchBase ? "merge-base" : (scope == .staged ? "HEAD" : "INDEX"))
        let toRef = cachedRefs?.to ?? (scope == .staged ? "INDEX" : "WORKTREE")
        var payload: [String: Any] = [
            "threadId": rawThreadID,
            "from": fromRef,
            "to": toRef,
            "oldPath": cachedFileMeta?.oldPath ?? path,
            "newPath": path,
            "changeType": cachedFileMeta?.changeType ?? "change",
        ]
        if let remote = route.remoteMachine { payload["machine"] = remote.wireObject }
        let params = LiveGoatCoreClientProjections.encodeJSON(payload)
        let raw = try await performCanonicalRPC(environmentID: route.transportEnvID, method: "vcs_diff_file_contents", paramsJSON: params)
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
        let route = try resolveDevSurfaceThreadRoute(scopedOrRawThreadID: threadID)
        let nextState = toggleReviewedDiffFileState(key: "\(route.logicalEnvID)::\(scope.rawValue)::\(path)")
        if let prRef = firstKnownPullRequestRef(),
           let prNum = LiveGoatCoreClientProjections.uint64Value(prRef["number"]), prNum > 0,
           let cwd = try? resolveAbsoluteWorkspaceCwd(route: route) {
            var payload: [String: Any] = ["cwd": cwd, "pullRequest": prRef, "input": ["path": path, "viewed": nextState]]
            if let remote = route.remoteMachine { payload["machine"] = remote.wireObject }
            let params = LiveGoatCoreClientProjections.encodeJSON(payload)
            _ = try? await performCanonicalRPC(environmentID: route.transportEnvID, method: "pull_request_set_file_viewed", paramsJSON: params, clientRequestID: UUID().uuidString)
        }
        return nextState
    }

    public func loadDiffReviewComments(threadID: String?, path: String) async throws -> [PrReviewCommentItem] {
        // Review comments are surfaced via `pull_request_get`; filter any cached comments matching `path`.
        cachedReviewComments(forPath: path)
    }

    // MARK: - Files Browser

    public func loadFilesSnapshot(threadID: String?, dirPath: String) async throws -> FilesSnapshot {
        let route = try resolveDevSurfaceThreadRoute(scopedOrRawThreadID: threadID)
        let scope = FilesScope(environmentId: route.logicalEnvID, threadId: route.rawThreadID.isEmpty ? nil : HostScopedThreadID.format(environmentID: route.logicalEnvID, threadID: route.rawThreadID))
        return try await loadFilesSnapshot(scope: scope, dirPath: dirPath)
    }

    public func setDirectoryExpanded(threadID: String?, dirPath: String, expanded: Bool) async throws -> FilesSnapshot {
        let route = try resolveDevSurfaceThreadRoute(scopedOrRawThreadID: threadID)
        let scope = FilesScope(environmentId: route.logicalEnvID, threadId: route.rawThreadID.isEmpty ? nil : HostScopedThreadID.format(environmentID: route.logicalEnvID, threadID: route.rawThreadID))
        return try await setDirectoryExpanded(scope: scope, dirPath: dirPath, expanded: expanded)
    }

    public func loadFilePreview(
        threadID: String?,
        path: String,
        startLine: Int,
        endLine: Int
    ) async throws -> FilePreviewResult {
        let route = try resolveDevSurfaceThreadRoute(scopedOrRawThreadID: threadID)
        let cwd = try resolveAbsoluteWorkspaceCwd(route: route)
        var payload: [String: Any] = ["cwd": cwd, "relativePath": path]
        if !route.rawThreadID.isEmpty { payload["threadId"] = route.rawThreadID }
        if let remote = route.remoteMachine { payload["machine"] = remote.wireObject }
        let params = LiveGoatCoreClientProjections.encodeJSON(payload)
        let raw = try await performCanonicalRPC(environmentID: route.transportEnvID, method: "workspace_read_file", paramsJSON: params, clientRequestID: UUID().uuidString)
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
        let route = try resolveDevSurfaceThreadRoute(scopedOrRawThreadID: threadID)
        let cwd = try resolveAbsoluteWorkspaceCwd(route: route)
        var payload: [String: Any] = ["input": ["cwd": cwd, "query": query, "limit": max(1, limit)]]
        if !route.rawThreadID.isEmpty { payload["threadId"] = route.rawThreadID }
        if let remote = route.remoteMachine { payload["machine"] = remote.wireObject }
        let params = LiveGoatCoreClientProjections.encodeJSON(payload)
        let raw = try await performCanonicalRPC(environmentID: route.transportEnvID, method: "workspace_search_entries", paramsJSON: params, clientRequestID: UUID().uuidString)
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
        let route = try resolveDevSurfaceThreadRoute(scopedOrRawThreadID: threadID)
        let scope = FilesScope(environmentId: route.logicalEnvID, threadId: route.rawThreadID.isEmpty ? nil : HostScopedThreadID.format(environmentID: route.logicalEnvID, threadID: route.rawThreadID))
        return try await invalidateFilePath(scope: scope, path: path)
    }

    // MARK: - Pull Requests

    public func loadPullRequests(filter: PrFilter) async throws -> PrSnapshot {
        let panel = try resolveActivePanelTransport()
        let cwd = try resolveAbsoluteWorkspaceCwd(
            transportEnvID: panel.transportEnvironmentID,
            logicalEnvID: panel.logicalEnvironmentID,
            rawThreadID: nil
        )
        let stateStr: String
        switch filter.state {
        case .open, .draft: stateStr = "open"
        case .closed: stateStr = "closed"
        case .merged: stateStr = "merged"
        case nil: stateStr = "all"
        }
        var payload: [String: Any] = [
            "cwd": cwd,
            "state": stateStr,
            "involvement": "all",
            "limit": 50,
        ]
        if let remote = panel.remoteMachine { payload["machine"] = remote.wireObject }
        let params = LiveGoatCoreClientProjections.encodeJSON(payload)
        let raw = try await performCanonicalRPC(
            environmentID: panel.transportEnvironmentID,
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
        let panel = try resolveActivePanelTransport()
        let cwd = try resolveAbsoluteWorkspaceCwd(
            transportEnvID: panel.transportEnvironmentID,
            logicalEnvID: panel.logicalEnvironmentID,
            rawThreadID: nil
        )
        let prRef = try requireValidPullRequestWireRef(for: prID)
        var payload: [String: Any] = [
            "cwd": cwd,
            "pullRequest": prRef,
        ]
        if let remote = panel.remoteMachine { payload["machine"] = remote.wireObject }
        let params = LiveGoatCoreClientProjections.encodeJSON(payload)
        let raw = try await performCanonicalRPC(
            environmentID: panel.transportEnvironmentID,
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
        let panel = try resolveActivePanelTransport()
        let prRef = try requireValidPullRequestWireRef(for: prID)
        var payload: [String: Any] = [
            "threadId": "",
            "pullRequest": prRef,
            "watching": watched,
        ]
        if let remote = panel.remoteMachine { payload["machine"] = remote.wireObject }
        let params = LiveGoatCoreClientProjections.encodeJSON(payload)
        _ = try await performCanonicalRPC(
            environmentID: panel.transportEnvironmentID,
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
        let panel = try resolveActivePanelTransport()
        let cwd = try resolveAbsoluteWorkspaceCwd(
            transportEnvID: panel.transportEnvironmentID,
            logicalEnvID: panel.logicalEnvironmentID,
            rawThreadID: nil
        )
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
        var payload: [String: Any] = [
            "cwd": cwd,
            "pullRequest": prRef,
            "input": input,
        ]
        if let remote = panel.remoteMachine { payload["machine"] = remote.wireObject }
        let params = LiveGoatCoreClientProjections.encodeJSON(payload)
        _ = try await performCanonicalRPC(
            environmentID: panel.transportEnvironmentID,
            method: method,
            paramsJSON: params,
            clientRequestID: UUID().uuidString
        )
        return try await loadPullRequestDetail(prID: prID)
    }

    // MARK: - Private M4-A Helpers

    private func resolveAbsoluteWorkspaceCwd(route: DevSurfaceThreadRoute) throws -> String {
        try resolveAbsoluteWorkspaceCwd(
            transportEnvID: route.transportEnvID,
            logicalEnvID: route.logicalEnvID,
            rawThreadID: route.rawThreadID.isEmpty ? nil : route.rawThreadID
        )
    }

    /// Resolves a canonical absolute workspace root for the given environment/thread (`P0-24`).
    /// Rust `forge/ws.rs` and `files/paths.rs` reject relative paths like `"."` with `RootNotAbsolute`.
    private func resolveAbsoluteWorkspaceCwd(
        transportEnvID: String,
        logicalEnvID: String,
        rawThreadID: String?
    ) throws -> String {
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
        let remoteNode = logicalEnvID != transportEnvID ? logicalEnvID : nil
        if let rawThreadID, !rawThreadID.isEmpty {
            if let root = isAbsolutePath(
                frames.threadCardMetadata(
                    environmentID: transportEnvID,
                    rawThreadID: rawThreadID,
                    remoteMachineNodeID: remoteNode
                )?.workspaceRoot
            ) {
                return root
            }
            let scoped = HostScopedThreadID.format(environmentID: logicalEnvID, threadID: rawThreadID)
            if let thread = frames.liveThreads().first(where: { $0.id == scoped }) {
                if let root = isAbsolutePath(thread.projectWorkspaceRoot) { return root }
                if !thread.projectID.isEmpty,
                   let proj = frames.catalog.liveProjects(environmentID: logicalEnvID).first(where: { $0.id == thread.projectID }),
                   let root = isAbsolutePath(proj.workspaceRoot) {
                    return root
                }
            }
        }
        if let projRoot = frames.catalog.liveProjects(environmentID: logicalEnvID).compactMap({ isAbsolutePath($0.workspaceRoot) }).first {
            return projRoot
        }
        if let threadRoot = frames.liveThreads()
            .filter({ $0.machineID == logicalEnvID })
            .compactMap({ isAbsolutePath($0.projectWorkspaceRoot) })
            .first {
            return threadRoot
        }
        if remoteNode == nil,
           let threadRoot = frames.liveThreads(environmentID: transportEnvID).compactMap({ isAbsolutePath($0.projectWorkspaceRoot) }).first {
            return threadRoot
        }
        throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("No absolute workspace folder is available on this computer."))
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
