import Foundation

/// Live PAR-13 Git & Workspace RPCs plus wire thread target helpers.
extension LiveGoatCoreClient {
    public func loadVcsCommits(threadID: String, runID: String? = nil) async throws -> LocalGitCommitListSnapshot {
        let target = try resolveReadPageTarget(threadID: threadID, machineID: nil)
        var payload: [String: Any] = ["threadId": target.wireThreadID]
        if let runID = runID?.trimmingCharacters(in: .whitespacesAndNewlines), !runID.isEmpty { payload["runId"] = runID }
        if let machine = target.remoteMachineWire { payload["machine"] = machine }
        let raw = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID, method: "vcs_commits",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload), clientRequestID: nil
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let listObj = (root["list"] as? [String: Any]) ?? root
        let commits: [LocalGitCommitRecord] = ((listObj["commits"] as? [[String: Any]]) ?? []).compactMap { item in
            guard let sha = item["sha"] as? String, !sha.isEmpty else { return nil }
            return LocalGitCommitRecord(
                sha: sha, subject: (item["subject"] as? String) ?? "",
                author: (item["author"] as? String) ?? "", committedAt: (item["committedAt"] as? String) ?? "",
                parents: (item["parents"] as? [String]) ?? []
            )
        }
        return LocalGitCommitListSnapshot(
            threadID: (root["threadId"] as? String) ?? target.wireThreadID,
            commits: commits, truncated: (listObj["truncated"] as? Bool) ?? false
        )
    }

    public func writeWorkspaceFile(
        environmentID: String?, cwd: String, threadID: String, relativePath: String,
        contents: String, expectedVersion: String? = nil, textFormat: WorkspaceFileTextFormat? = nil
    ) async throws -> WorkspaceFileWrittenResult {
        let trimmedCwd = cwd.trimmingCharacters(in: .whitespacesAndNewlines)
        let trimmedPath = relativePath.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedCwd.isEmpty, !trimmedPath.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "workspace_write_file requires non-empty cwd and relativePath.")
        }
        let target = try resolveReadPageTarget(
            threadID: threadID, machineID: environmentID?.isEmpty == false ? environmentID : nil
        )
        var payload: [String: Any] = [
            "cwd": trimmedCwd, "threadId": target.wireThreadID, "relativePath": trimmedPath, "contents": contents,
        ]
        if let expectedVersion = expectedVersion?.trimmingCharacters(in: .whitespacesAndNewlines), !expectedVersion.isEmpty {
            payload["expectedVersion"] = expectedVersion
        }
        if let textFormat { payload["textFormat"] = textFormat.wireObject() }
        if let machine = target.remoteMachineWire { payload["machine"] = machine }
        let raw = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID, method: "workspace_write_file",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload), clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let writtenObj = (root["workspaceFileWritten"] as? [String: Any]) ?? root
        return WorkspaceFileWrittenResult(
            relativePath: (writtenObj["relativePath"] as? String) ?? trimmedPath,
            version: writtenObj["version"] as? String
        )
    }

    private func performPanelWorkspaceRPC(
        environmentID: String?,
        cwd: String,
        threadID: String?,
        method: String,
        extraFields: [String: Any] = [:],
        emptyCwdError: String
    ) async throws -> [String: Any] {
        let trimmedCwd = cwd.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedCwd.isEmpty else { throw GoatCoreError.rpcFailure(message: emptyCwdError) }
        let panel = try resolvePanelTransport(for: environmentID?.isEmpty == false ? environmentID : nil)
        var payload = extraFields
        if payload["input"] == nil { payload["cwd"] = trimmedCwd }
        if let tid = threadID?.trimmingCharacters(in: .whitespacesAndNewlines), !tid.isEmpty {
            payload["threadId"] = HostScopedThreadID.rawThreadID(from: tid)
        }
        if let remote = panel.remoteMachine { payload["machine"] = remote.wireObject }
        let raw = try await performCanonicalRPC(
            environmentID: panel.transportEnvironmentID, method: method,
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload), clientRequestID: UUID().uuidString
        )
        return LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
    }

    public func deleteGitBranch(
        environmentID: String?, cwd: String, branch: String, force: Bool? = nil, threadID: String? = nil
    ) async throws -> GitDeleteBranchOutcome {
        let trimmedBranch = branch.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedBranch.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "git_delete_branch requires non-empty cwd and branch.")
        }
        var extra: [String: Any] = ["branch": trimmedBranch]
        if let force { extra["force"] = force }
        let root = try await performPanelWorkspaceRPC(
            environmentID: environmentID, cwd: cwd, threadID: threadID, method: "git_delete_branch",
            extraFields: extra, emptyCwdError: "git_delete_branch requires non-empty cwd and branch."
        )
        let resObj = (root["gitDeleteBranch"] as? [String: Any]) ?? root
        return GitDeleteBranchOutcome(
            branch: (resObj["branch"] as? String) ?? trimmedBranch,
            forced: (resObj["forced"] as? Bool) ?? (force ?? false),
            deletedSHA: (resObj["deletedSha"] as? String) ?? ""
        )
    }

    public func preparePullRequestThread(
        environmentID: String?, cwd: String, reference: String, mode: GitPreparePullRequestMode, threadID: String? = nil
    ) async throws -> GitPreparePullRequestThreadOutcome {
        let trimmedRef = reference.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedRef.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "git_prepare_pull_request_thread requires non-empty cwd and reference.")
        }
        let root = try await performPanelWorkspaceRPC(
            environmentID: environmentID, cwd: cwd, threadID: threadID, method: "git_prepare_pull_request_thread",
            extraFields: ["reference": trimmedRef, "mode": mode.rawValue],
            emptyCwdError: "git_prepare_pull_request_thread requires non-empty cwd and reference."
        )
        let prepObj = (root["gitPreparePullRequestThread"] as? [String: Any]) ?? root
        let prObj = (prepObj["pullRequest"] as? [String: Any]) ?? [:]
        let summary = GitResolvedPullRequestSummary(
            number: LiveGoatCoreClientProjections.uint64Value(prObj["number"]).map(Int.init) ?? 0,
            title: (prObj["title"] as? String) ?? "", url: (prObj["url"] as? String) ?? "",
            baseBranch: (prObj["baseBranch"] as? String) ?? "", headBranch: (prObj["headBranch"] as? String) ?? "",
            state: (prObj["state"] as? String) ?? "open"
        )
        return GitPreparePullRequestThreadOutcome(
            pullRequest: summary,
            branch: (prepObj["branch"] as? String) ?? summary.headBranch,
            worktreePath: prepObj["worktreePath"] as? String,
            isOnPullRequestHead: (prepObj["isOnPullRequestHead"] as? Bool) ?? false
        )
    }

    public func refreshVcsUpstream(
        environmentID: String?, cwd: String, threadID: String? = nil, includePR: Bool? = nil, includeBranchChanges: Bool? = nil
    ) async throws -> ThreadGitStatusSummary {
        var extra: [String: Any] = [:]
        if let includePR { extra["includePr"] = includePR }
        if let includeBranchChanges { extra["includeBranchChanges"] = includeBranchChanges }
        let root = try await performPanelWorkspaceRPC(
            environmentID: environmentID, cwd: cwd, threadID: threadID, method: "vcs_refresh_upstream",
            extraFields: extra, emptyCwdError: "vcs_refresh_upstream requires non-empty cwd."
        )
        let statusObj = (root["gitStatus"] as? [String: Any]) ?? root
        let workingTree = statusObj["workingTree"] as? [String: Any]
        let files = (workingTree?["files"] as? [[String: Any]]) ?? []
        let prObj = statusObj["pr"] as? [String: Any]
        let openPR: ThreadOpenChangeRequest? = {
            guard let prObj, (prObj["state"] as? String)?.lowercased() == "open",
                  let number = LiveGoatCoreClientProjections.uint64Value(prObj["number"]).map(Int.init),
                  let url = prObj["url"] as? String, !url.isEmpty else { return nil }
            return ThreadOpenChangeRequest(number: number, url: url)
        }()
        let providerObj = statusObj["sourceControlProvider"] as? [String: Any]
        let provider = ((providerObj?["kind"] as? String) ?? (statusObj["provider"] as? String) ?? "").lowercased()
        let terminology: ChangeRequestTerminology = switch provider {
        case "gitlab": .mergeRequest
        case "unknown", "": .changeRequest
        default: .pullRequest
        }
        return ThreadGitStatusSummary(
            isRepo: (statusObj["isRepo"] as? Bool) ?? true,
            refName: statusObj["refName"] as? String ?? statusObj["branch"] as? String,
            hasWorkingTreeChanges: (statusObj["hasWorkingTreeChanges"] as? Bool) ?? (workingTree?["hasChanges"] as? Bool) ?? !files.isEmpty,
            changedFileCount: files.count,
            aheadCount: LiveGoatCoreClientProjections.uint64Value(statusObj["aheadCount"]).map(Int.init) ?? 0,
            behindCount: LiveGoatCoreClientProjections.uint64Value(statusObj["behindCount"]).map(Int.init) ?? 0,
            aheadOfDefaultCount: LiveGoatCoreClientProjections.uint64Value(statusObj["aheadOfDefaultCount"]).map(Int.init),
            hasUpstream: (statusObj["hasUpstream"] as? Bool) ?? false,
            hasPrimaryRemote: (statusObj["hasPrimaryRemote"] as? Bool) ?? true,
            isDefaultRef: (statusObj["isDefaultRef"] as? Bool) ?? false,
            openChangeRequest: openPR,
            terminology: terminology,
            canCreateChangeRequest: !provider.isEmpty && provider != "unknown"
        )
    }

    public func loadWorkspaceGitStatus(
        environmentID: String?, cwd: String, threadID: String? = nil
    ) async throws -> WorkspaceGitStatusSnapshot {
        let root = try await performPanelWorkspaceRPC(
            environmentID: environmentID, cwd: cwd, threadID: threadID, method: "workspace_git_status",
            emptyCwdError: "workspace_git_status requires non-empty cwd."
        )
        let statusObj = (root["workspaceGitStatus"] as? [String: Any]) ?? root
        let entries: [WorkspaceGitStatusItem] = ((statusObj["entries"] as? [[String: Any]]) ?? []).compactMap { item in
            guard let path = item["path"] as? String, !path.isEmpty else { return nil }
            return WorkspaceGitStatusItem(path: path, status: (item["status"] as? String) ?? "modified")
        }
        return WorkspaceGitStatusSnapshot(entries: entries, truncated: (statusObj["truncated"] as? Bool) ?? false)
    }

    public func searchWorkspaceContents(
        environmentID: String?, cwd: String, query: String, limit: Int = 100,
        caseSensitive: Bool = false, wholeWord: Bool = false, useRegex: Bool = false, threadID: String? = nil
    ) async throws -> WorkspaceSearchContentsSnapshot {
        let trimmedCwd = cwd.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedCwd.isEmpty, !query.isEmpty, query.utf16.count <= 256 else {
            throw GoatCoreError.rpcFailure(message: "workspace_search_contents requires non-empty cwd and query (1..=256 UTF-16 units).")
        }
        let inputObj: [String: Any] = [
            "cwd": trimmedCwd, "query": query, "limit": max(1, min(500, limit)),
            "caseSensitive": caseSensitive, "wholeWord": wholeWord, "useRegex": useRegex,
        ]
        let root = try await performPanelWorkspaceRPC(
            environmentID: environmentID, cwd: trimmedCwd, threadID: threadID, method: "workspace_search_contents",
            extraFields: ["input": inputObj],
            emptyCwdError: "workspace_search_contents requires non-empty cwd and query (1..=256 UTF-16 units)."
        )
        let searchObj = (root["workspaceSearchContents"] as? [String: Any]) ?? root
        let matches: [WorkspaceContentSearchMatch] = ((searchObj["matches"] as? [[String: Any]]) ?? []).compactMap { item in
            guard let path = item["path"] as? String, !path.isEmpty else { return nil }
            let ranges: [WorkspaceContentMatchRange] = ((item["matchRanges"] as? [[String: Any]]) ?? []).compactMap { r in
                guard let start = LiveGoatCoreClientProjections.uint64Value(r["start"]).map(Int.init),
                      let end = LiveGoatCoreClientProjections.uint64Value(r["end"]).map(Int.init) else { return nil }
                return WorkspaceContentMatchRange(start: start, end: end)
            }
            return WorkspaceContentSearchMatch(
                path: path, lineNumber: LiveGoatCoreClientProjections.uint64Value(item["lineNumber"]).map(Int.init) ?? 1,
                lineContent: (item["lineContent"] as? String) ?? "", matchRanges: ranges
            )
        }
        return WorkspaceSearchContentsSnapshot(
            matches: matches,
            truncated: (searchObj["truncated"] as? Bool) ?? false,
            regexFallbackError: searchObj["regexFallbackError"] as? String
        )
    }

    static func unwrapWireThreadID(_ raw: String) -> String {
        let stripped = HostScopedThreadID.rawThreadID(from: raw.trimmingCharacters(in: .whitespacesAndNewlines))
        if stripped.hasPrefix("goat2-remote:") {
            let parts = stripped.split(separator: ":", maxSplits: 2, omittingEmptySubsequences: false)
            if parts.count == 3 { return String(parts[2]).trimmingCharacters(in: .whitespacesAndNewlines) }
        }
        return stripped
    }

    func resolveDirectOneHopThreadTarget(threadID: String, operation: String) throws -> (environmentID: String, wireThreadID: String) {
        let resolved = try resolveReadPageTarget(
            threadID: threadID, machineID: HostScopedThreadID.environmentID(from: threadID)
        )
        if let remoteNode = resolved.remoteMachineWire?["nodeId"] as? String, !remoteNode.isEmpty {
            let directEnvID: String? = lock.withLock {
                if pairedMachines[remoteNode] != nil, socketIDByEnv[remoteNode] != nil, !revokedEnvIDs.contains(remoteNode) {
                    return remoteNode
                }
                if let match = pairedMachines.values.first(where: { $0.nodeID == remoteNode }),
                   socketIDByEnv[match.environmentID] != nil, !revokedEnvIDs.contains(match.environmentID) {
                    return match.environmentID
                }
                return nil
            }
            guard let directEnvID else {
                throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("\(operation) requires direct pairing with that host."))
            }
            return (directEnvID, resolved.wireThreadID)
        }
        return (resolved.transportEnvironmentID, resolved.wireThreadID)
    }
}
