import Foundation

/// Live `FilesScope` (Files browser & file viewer) and Terminal (`subscribeTerminalOutput`,
/// `terminalAccess`, `openTerminal`, `resizeTerminal`, `runTerminalProjectScript`,
/// `loadTerminalLauncherSnapshot`, `createTerminalBackingThread`) bindings on `LiveGoatCoreClient`.
extension LiveGoatCoreClient {
    // MARK: - FilesScope Resolution

    private func resolveFilesScopeTarget(_ scope: FilesScope) throws -> (envID: String, cwd: String, rawThreadID: String?) {
        let explicitEnv = scope.environmentId.trimmingCharacters(in: .whitespacesAndNewlines)
        let scopedThread = scope.threadId?.trimmingCharacters(in: .whitespacesAndNewlines)
        let envID: String
        let rawThreadID: String?
        if let scopedThread, !scopedThread.isEmpty {
            let parsedEnv = HostScopedThreadID.environmentID(from: scopedThread)
            envID = try resolveEnvironmentID(explicit: explicitEnv.isEmpty ? parsedEnv : explicitEnv)
            rawThreadID = HostScopedThreadID.rawThreadID(from: scopedThread)
        } else {
            envID = try resolveEnvironmentID(explicit: explicitEnv.isEmpty ? nil : explicitEnv)
            rawThreadID = nil
        }

        let explicitCwd = scope.cwd?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        if !explicitCwd.isEmpty {
            return (envID, explicitCwd, rawThreadID)
        }
        if let rawThreadID, !rawThreadID.isEmpty,
           let meta = frames.threadCardMetadata(environmentID: envID, rawThreadID: rawThreadID),
           let root = meta.workspaceRoot?.trimmingCharacters(in: .whitespacesAndNewlines),
           !root.isEmpty {
            return (envID, root, rawThreadID)
        }
        if let projectID = scope.projectId?.trimmingCharacters(in: .whitespacesAndNewlines), !projectID.isEmpty,
           let project = frames.catalog.liveProjects(environmentID: envID).first(where: { $0.id == projectID }) {
            let root = project.workspaceRoot.trimmingCharacters(in: .whitespacesAndNewlines)
            if !root.isEmpty {
                return (envID, root, rawThreadID)
            }
        }
        return (envID, ".", rawThreadID)
    }

    // MARK: - Files Host Operations (`FilesScope`)

    public func canReadFiles(scope: FilesScope) async throws -> Bool {
        let (envID, _, _) = try resolveFilesScopeTarget(scope)
        guard (try? requireAttachedSocket(for: envID)) != nil else { return false }
        let snap = frames.botSettings.snapshot(for: envID)
        guard snap.phoneHelloReceived else { return false }
        guard let scopes = snap.scopes else { return true }
        return scopes.contains("filesystem:read")
    }

    public func canWriteFiles(scope: FilesScope) async throws -> Bool {
        let (envID, _, _) = try resolveFilesScopeTarget(scope)
        guard (try? requireAttachedSocket(for: envID)) != nil else { return false }
        let snap = frames.botSettings.snapshot(for: envID)
        guard snap.phoneHelloReceived else { return false }
        guard let scopes = snap.scopes else { return true }
        return scopes.contains("filesystem:write")
    }

    private func fetchWorkspaceDirectoryEntries(
        envID: String,
        cwd: String,
        rawThreadID: String?,
        dirPath: String
    ) async throws -> (entries: [FileTreeEntryItem], revision: UInt64?) {
        let normalizedDir = LiveFileTreeCache.normalizeDirPath(dirPath)
        var payload: [String: Any] = [
            "cwd": cwd,
            "directoryPath": normalizedDir,
        ]
        if let rawThreadID, !rawThreadID.isEmpty {
            payload["threadId"] = rawThreadID
        }
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "workspace_list_entries",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        let listing = LiveDevSurfacesCodec.unwrapObject(raw, keys: ["workspaceListing"])
        let items = LiveDevSurfacesCodec.parseEntries(from: listing)
        return (items, LiveGoatCoreClientProjections.uint64Value(listing?["revision"]))
    }

    public func loadFilesSnapshot(scope: FilesScope, dirPath: String) async throws -> FilesSnapshot {
        let (envID, cwd, rawThreadID) = try resolveFilesScopeTarget(scope)
        let key = LiveFileTreeCache.scopeKey(environmentID: envID, cwd: cwd, rawThreadID: rawThreadID)
        let fetched = try await fetchWorkspaceDirectoryEntries(
            envID: envID,
            cwd: cwd,
            rawThreadID: rawThreadID,
            dirPath: dirPath
        )
        return fileTreeCache.storeListing(
            scopeKey: key,
            dirPath: dirPath,
            entries: fetched.entries,
            serverRevision: fetched.revision,
            markExpanded: false
        )
    }

    public func setDirectoryExpanded(scope: FilesScope, dirPath: String, expanded: Bool) async throws -> FilesSnapshot {
        let (envID, cwd, rawThreadID) = try resolveFilesScopeTarget(scope)
        let key = LiveFileTreeCache.scopeKey(environmentID: envID, cwd: cwd, rawThreadID: rawThreadID)
        let normalizedDir = LiveFileTreeCache.normalizeDirPath(dirPath)
        if !expanded {
            if let collapsed = fileTreeCache.setCollapsed(scopeKey: key, dirPath: normalizedDir) {
                return collapsed
            }
            return try await loadFilesSnapshot(scope: scope, dirPath: "")
        }
        if !fileTreeCache.hasDirectory(scopeKey: key, dirPath: "") {
            let rootFetched = try await fetchWorkspaceDirectoryEntries(
                envID: envID,
                cwd: cwd,
                rawThreadID: rawThreadID,
                dirPath: ""
            )
            _ = fileTreeCache.storeListing(
                scopeKey: key,
                dirPath: "",
                entries: rootFetched.entries,
                serverRevision: rootFetched.revision,
                markExpanded: false
            )
        }
        let fetched = try await fetchWorkspaceDirectoryEntries(
            envID: envID,
            cwd: cwd,
            rawThreadID: rawThreadID,
            dirPath: normalizedDir
        )
        return fileTreeCache.storeListing(
            scopeKey: key,
            dirPath: normalizedDir,
            entries: fetched.entries,
            serverRevision: fetched.revision,
            markExpanded: true
        )
    }

    public func searchFiles(scope: FilesScope, query: String, limit: Int) async throws -> [FileSearchMatchItem] {
        let (envID, cwd, rawThreadID) = try resolveFilesScopeTarget(scope)
        var payload: [String: Any] = [
            "input": [
                "cwd": cwd,
                "query": query,
                "limit": max(1, min(200, limit)),
            ] as [String: Any],
        ]
        if let rawThreadID, !rawThreadID.isEmpty {
            payload["threadId"] = rawThreadID
        }
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "workspace_search_entries",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw)
        let container = (root?["workspaceSearchEntries"] as? [String: Any]) ?? root
        let matches = (container?["entries"] as? [[String: Any]]) ?? (container?["matches"] as? [[String: Any]]) ?? []
        return matches.compactMap { dict in
            guard let path = (dict["path"] as? String) ?? (dict["relativePath"] as? String), !path.isEmpty else {
                return nil
            }
            let name = (dict["name"] as? String) ?? URL(fileURLWithPath: path).lastPathComponent
            let kindStr = ((dict["kind"] as? String) ?? "file").lowercased()
            let kind: FileEntryKind = (kindStr == "directory" || kindStr == "dir")
                ? .directory
                : (kindStr == "symlink" ? .symlink : .file)
            return FileSearchMatchItem(path: path, name: name, kind: kind, score: (dict["score"] as? Int) ?? 1)
        }
    }

    public func invalidateFilePath(scope: FilesScope, path: String) async throws -> FilesSnapshot {
        try await loadFilesSnapshot(scope: scope, dirPath: path)
    }

    public func createDirectory(scope: FilesScope, path: String) async throws {
        let (envID, cwd, rawThreadID) = try resolveFilesScopeTarget(scope)
        let trimmed = path.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            throw GoatFolderRefusal(reason: "invalid_name", message: "Folder name cannot be empty.")
        }
        if let rawThreadID, !rawThreadID.isEmpty {
            let params = LiveGoatCoreClientProjections.encodeJSON([
                "cwd": cwd,
                "threadId": rawThreadID,
                "relativePath": trimmed,
            ])
            _ = try await performCanonicalRPC(
                environmentID: envID,
                method: "workspace_create_directory",
                paramsJSON: params,
                clientRequestID: UUID().uuidString
            )
        } else {
            let nsPath = trimmed as NSString
            let name = nsPath.lastPathComponent
            let subParent = nsPath.deletingLastPathComponent
            let parentPath = subParent.isEmpty ? cwd : (cwd as NSString).appendingPathComponent(subParent)
            let params = LiveGoatCoreClientProjections.encodeJSON([
                "parentPath": parentPath,
                "name": name,
            ])
            _ = try await performCanonicalRPC(
                environmentID: envID,
                method: "create_directory",
                paramsJSON: params,
                clientRequestID: UUID().uuidString
            )
        }
    }

    public func loadFileContent(scope: FilesScope, path: String) async throws -> GoatFileContent {
        let (envID, cwd, rawThreadID) = try resolveFilesScopeTarget(scope)
        var payload: [String: Any] = [
            "cwd": cwd,
            "relativePath": path,
        ]
        if let rawThreadID, !rawThreadID.isEmpty {
            payload["threadId"] = rawThreadID
        }
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "workspace_read_file",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw)
        let fileObj = (root?["workspaceFile"] as? [String: Any]) ?? root
        let contents = (fileObj?["contents"] as? String)
            ?? (fileObj?["content"] as? String)
            ?? (fileObj?["text"] as? String)
            ?? ""
        let truncated = (fileObj?["truncated"] as? Bool) ?? false
        return GoatFileContent(contents: contents, truncated: truncated)
    }

    public func fileAssetURL(scope: FilesScope, path: String) async throws -> URL {
        let (envID, cwd, rawThreadID) = try resolveFilesScopeTarget(scope)
        var payload: [String: Any] = [
            "cwd": cwd,
            "relativePath": path,
        ]
        if let rawThreadID, !rawThreadID.isEmpty {
            payload["threadId"] = rawThreadID
        }
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "workspace_asset_url",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw)
        let assetObj = (root?["assetUrl"] as? [String: Any]) ?? root
        guard let relativeURL = (assetObj?["relativeUrl"] as? String)
            ?? (assetObj?["url"] as? String),
              !relativeURL.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Host did not return a workspace asset URL.")
        }
        let httpReq = try makePenHttpRequest(
            environmentID: envID,
            method: "GET",
            path: relativeURL,
            timeoutMs: 30_000
        )
        let binary = try await bridge.penHttpFetchData(request: httpReq, maxBytes: 50 * 1024 * 1024)
        guard (200..<300).contains(binary.status) else {
            throw GoatCoreError.rpcFailure(message: "Could not download file asset (HTTP \(binary.status)).")
        }
        let ext = URL(fileURLWithPath: path).pathExtension
        let fileName = ext.isEmpty ? "asset-\(UUID().uuidString)" : "asset-\(UUID().uuidString).\(ext)"
        let cacheDir = FileManager.default.temporaryDirectory.appendingPathComponent("goat-workspace-assets", isDirectory: true)
        try FileManager.default.createDirectory(at: cacheDir, withIntermediateDirectories: true)
        Self.pruneTempDirectory(cacheDir, maxFiles: 32)
        let dest = cacheDir.appendingPathComponent(fileName)
        try binary.data.write(to: dest, options: .atomic)
        return dest
    }

    static func pruneTempDirectory(_ directory: URL, maxFiles: Int) {
        let fm = FileManager.default
        guard let urls = try? fm.contentsOfDirectory(
            at: directory,
            includingPropertiesForKeys: [.contentModificationDateKey],
            options: [.skipsHiddenFiles]
        ), urls.count > maxFiles else {
            return
        }
        let sorted = urls.sorted { lhs, rhs in
            let lDate = (try? lhs.resourceValues(forKeys: [.contentModificationDateKey]).contentModificationDate) ?? .distantPast
            let rDate = (try? rhs.resourceValues(forKeys: [.contentModificationDateKey]).contentModificationDate) ?? .distantPast
            return lDate < rDate
        }
        for stale in sorted.prefix(urls.count - maxFiles) {
            try? fm.removeItem(at: stale)
        }
    }

    public func fileKind(scope: FilesScope, path: String) async throws -> FileEntryKind {
        let trimmed = path.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.isEmpty || trimmed == "." || trimmed == "/" {
            return .directory
        }
        let ns = trimmed as NSString
        let parent = ns.deletingLastPathComponent
        let targetName = ns.lastPathComponent
        if let listing = try? await loadFilesSnapshot(scope: scope, dirPath: parent),
           let match = listing.visibleEntries.first(where: { $0.path == trimmed || $0.name == targetName }) {
            return match.kind
        }
        _ = try await loadFileContent(scope: scope, path: trimmed)
        return .file
    }

    // MARK: - Terminal Host Operations (s6b / s6t)

    public func terminalAccess(environmentID: String) async throws -> TerminalAccess {
        let envID = try resolveEnvironmentID(explicit: environmentID.isEmpty ? nil : environmentID)
        _ = try requireAttachedSocket(for: envID)
        let snap = frames.botSettings.snapshot(for: envID)
        let scopes = snap.scopes
        let canRead = scopes.map { $0.contains("terminal:read") || $0.contains("terminal:operate") } ?? true
        let canOperate = scopes.map { $0.contains("terminal:operate") } ?? true
        return TerminalAccess(canRead: canRead, canOperate: canOperate, isMac: snap.hostPlatformIsMac)
    }

    public func subscribeTerminalOutput(sessionID: String) async throws -> AsyncThrowingStream<Data, any Error> {
        let existing = cachedTerminalSession(id: sessionID)
        let envID = try resolveEnvironmentID(explicit: existing?.environmentID)
        let socketID = try requireAttachedSocket(for: envID)
        let cols = existing?.dimensions.cols ?? 80
        let rows = existing?.dimensions.rows ?? 24
        var params: [String: Any] = [
            "terminalId": sessionID,
            "cols": cols,
            "rows": rows,
            "resizeNotifications": true,
        ]
        if let tid = existing?.threadID, !tid.isEmpty {
            params["threadId"] = HostScopedThreadID.rawThreadID(from: tid)
        }
        try bridge.subscribeTopic(
            socketID: socketID,
            environmentID: envID,
            topic: "subscribe_terminal",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            cursor: nil
        )
        return frames.botSettings.terminalOutput.subscribe(environmentID: envID, sessionID: sessionID)
    }

    public func openTerminal(threadID: String?, terminalID: String) async throws -> TerminalSnapshot {
        let snapshot = try await loadTerminalSnapshot(threadID: threadID)
        if snapshot.sessions.contains(where: { $0.sessionID == terminalID }) {
            return TerminalSnapshot(
                revision: snapshot.revision,
                activeSessionID: terminalID,
                sessions: snapshot.sessions
            )
        }
        let created = try await createTerminalSession(threadID: threadID, cwd: nil, title: terminalID)
        var all = snapshot.sessions
        if !all.contains(where: { $0.sessionID == created.sessionID }) {
            all.append(created)
        }
        return TerminalSnapshot(
            revision: snapshot.revision &+ 1,
            activeSessionID: created.sessionID,
            sessions: all
        )
    }

    public func openTerminal(
        environmentID: String,
        threadID: String?,
        terminalID: String,
        cwd: String?,
        initialInput: String?
    ) async throws -> TerminalSnapshot {
        let envID = try resolveEnvironmentID(explicit: environmentID.isEmpty ? nil : environmentID)
        let rawThreadID: String
        if let threadID, !threadID.isEmpty {
            rawThreadID = HostScopedThreadID.rawThreadID(from: threadID)
        } else {
            let (_, resolved) = try resolveEnvironmentAndThread(scopedOrRawThreadID: nil)
            rawThreadID = resolved
        }
        var payload: [String: Any] = [
            "threadId": rawThreadID,
            "cols": 80,
            "rows": 24,
        ]
        if let cwd, !cwd.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            payload["cwd"] = cwd
        }
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "terminal_open",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let termObj = (root["terminal"] as? [String: Any]) ?? root
        let resolvedID = (termObj["terminalId"] as? String)
            ?? (termObj["id"] as? String)
            ?? terminalID
        let resolvedStatus: TerminalStatus = {
            if let live = termObj["live"] as? Bool {
                return live ? .running : .exited
            }
            return TerminalStatus(rawValue: ((termObj["status"] as? String) ?? "running").lowercased()) ?? .running
        }()
        let item = TerminalSessionItem(
            sessionID: resolvedID,
            environmentID: envID,
            threadID: rawThreadID,
            cwd: (termObj["cwd"] as? String) ?? cwd ?? ".",
            status: resolvedStatus,
            dimensions: TerminalDimensions(
                cols: (termObj["cols"] as? Int) ?? 80,
                rows: (termObj["rows"] as? Int) ?? 24
            ),
            metadata: TerminalMetadata(
                title: (termObj["title"] as? String) ?? "Terminal",
                scrollbackLines: (termObj["scrollbackLines"] as? Int) ?? 0
            )
        )
        rememberTerminalSessions([item])
        notifyTerminalsChanged()
        if let initialInput, !initialInput.isEmpty {
            _ = try await sendTerminalInput(sessionID: resolvedID, input: initialInput)
        }
        let sessions = allCachedTerminalSessions().filter { $0.environmentID == envID }
        return TerminalSnapshot(
            revision: 1,
            activeSessionID: resolvedID,
            sessions: sessions.isEmpty ? [item] : sessions
        )
    }

    public func resizeTerminal(sessionID: String, cols: Int, rows: Int) async throws -> TerminalSessionItem {
        let clampedCols = max(1, min(1000, cols))
        let clampedRows = max(1, min(500, rows))
        let existing = cachedTerminalSession(id: sessionID)
        let envID = try resolveEnvironmentID(explicit: existing?.environmentID)
        var frame: [String: Any] = [
            "type": "terminal_resize",
            "terminalId": sessionID,
            "cols": clampedCols,
            "rows": clampedRows,
        ]
        if let tid = existing?.threadID, !tid.isEmpty {
            frame["threadId"] = HostScopedThreadID.rawThreadID(from: tid)
        }
        try sendFireAndForgetFrame(environmentID: envID, frameJSON: LiveGoatCoreClientProjections.encodeJSON(frame))
        let updated = TerminalSessionItem(
            sessionID: sessionID,
            environmentID: envID,
            threadID: existing?.threadID ?? "",
            cwd: existing?.cwd ?? ".",
            status: existing?.status ?? .running,
            exitCode: existing?.exitCode,
            dimensions: TerminalDimensions(cols: clampedCols, rows: clampedRows),
            metadata: existing?.metadata ?? TerminalMetadata(title: "Terminal", scrollbackLines: 0),
            reconnectGeneration: existing?.reconnectGeneration ?? 1,
            cursor: existing?.cursor ?? TerminalCursor(),
            outputLines: existing?.outputLines ?? []
        )
        rememberTerminalSessions([updated])
        return updated
    }

    public func runTerminalProjectScript(threadID: String?, scriptID: String) async throws -> TerminalSnapshot {
        let (envID, rawThreadID) = try resolveEnvironmentAndThread(scopedOrRawThreadID: threadID)
        let meta = frames.threadCardMetadata(environmentID: envID, rawThreadID: rawThreadID)
        guard let script = frames.botSettings.runtimeStore.projectScript(
            environmentID: envID,
            projectID: meta?.projectID,
            scriptID: scriptID
        ) else {
            throw GoatCoreError.rpcFailure(message: "Project script '\(scriptID)' is not configured on this computer.")
        }
        var payload: [String: Any] = [
            "threadId": rawThreadID,
            "cols": 80,
            "rows": 24,
            "shell": ["/bin/sh", "-lc", script.command],
        ]
        if let cwd = meta?.workspaceRoot, !cwd.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            payload["cwd"] = cwd
        }
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "terminal_open",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let termObj = (root["terminal"] as? [String: Any]) ?? root
        let resolvedID = (termObj["terminalId"] as? String)
            ?? (termObj["id"] as? String)
            ?? "term-\(UUID().uuidString)"
        let liveFlag = (termObj["live"] as? Bool) ?? true
        let created = TerminalSessionItem(
            sessionID: resolvedID,
            environmentID: envID,
            threadID: rawThreadID,
            cwd: (termObj["cwd"] as? String) ?? meta?.workspaceRoot ?? ".",
            status: liveFlag ? .running : .exited,
            dimensions: TerminalDimensions(
                cols: (termObj["cols"] as? Int) ?? 80,
                rows: (termObj["rows"] as? Int) ?? 24
            ),
            metadata: TerminalMetadata(
                title: (termObj["title"] as? String) ?? script.name,
                scrollbackLines: (termObj["scrollbackLines"] as? Int) ?? 0
            )
        )
        rememberTerminalSessions([created])
        notifyTerminalsChanged()
        let all = allCachedTerminalSessions().filter { $0.environmentID == envID }
        return TerminalSnapshot(
            revision: 1,
            activeSessionID: created.sessionID,
            sessions: all.isEmpty ? [created] : all
        )
    }

    public func loadTerminalLauncherSnapshot() async throws -> TerminalLauncherSnapshot {
        let state: (order: [String], records: [String: PersistedPairedMachineRecord], statuses: [String: MachineConnectionStatus], active: String?) = lock.withLock {
            (machineOrder, pairedMachines, connectionStatusByEnv, activeMachineID)
        }
        let machines: [TerminalLauncherMachineInfo] = state.order.compactMap { envID in
            guard let record = state.records[envID] else { return nil }
            let status = state.statuses[envID] ?? .offline
            let awake = status == .online || status == .degraded
            let snap = frames.botSettings.snapshot(for: envID)
            let canOperate = snap.scopes.map { $0.contains("terminal:operate") } ?? true
            return TerminalLauncherMachineInfo(
                id: envID,
                nodeId: record.nodeID,
                label: frames.hostLabel(for: envID) ?? record.displayName,
                transportEnvironmentId: envID,
                isAwake: awake,
                canOperateTerminal: canOperate
            )
        }

        let liveThreads = frames.liveThreads()
        let projectsByEnv: [String: [String: String]] = Dictionary(uniqueKeysWithValues: state.order.map { envID in
            let map = Dictionary(uniqueKeysWithValues: frames.catalog.liveProjects(environmentID: envID).compactMap { p -> (String, String)? in
                let root = p.workspaceRoot.trimmingCharacters(in: .whitespacesAndNewlines)
                guard !root.isEmpty else { return nil }
                return (p.id, root)
            })
            return (envID, map)
        })

        let threads: [TerminalLauncherThreadInfo] = liveThreads.map { thread in
            let rawID = HostScopedThreadID.rawThreadID(from: thread.id)
            let envID = thread.machineID
            let meta = frames.threadCardMetadata(environmentID: envID, rawThreadID: rawID)
            let projRoot = thread.projectID.isEmpty ? nil : projectsByEnv[envID]?[thread.projectID]
            return TerminalLauncherThreadInfo(
                threadId: rawID,
                environmentId: envID,
                remoteMachineNodeId: nil,
                projectId: thread.projectID.isEmpty ? nil : thread.projectID,
                worktreePath: meta?.workspaceRoot,
                projectWorkspaceRoot: projRoot,
                updatedAtMs: Int64((thread.updatedAt?.timeIntervalSince1970 ?? 0) * 1000),
                isSideChat: meta?.sideChatOfThreadID != nil
            )
        }

        let primaryID = state.active ?? state.order.first
        let primarySnap = primaryID.map { frames.botSettings.snapshot(for: $0) }
        let executionConfig = TerminalLauncherExecutionConfig(
            primaryEnvironmentId: primaryID,
            localNodeId: primaryID.flatMap { state.records[$0]?.nodeID },
            localName: primaryID.flatMap { frames.hostLabel(for: $0) ?? state.records[$0]?.displayName } ?? "",
            hubNodeId: primarySnap?.fleetHomeNodeID,
            fleetKnown: primarySnap?.fleetReceived ?? false,
            defaultExecutionMachineSetting: primarySnap?.defaultExecutionMachineSetting ?? "last",
            settingsKnown: primarySnap?.settingsReceived ?? false,
            settingsReadFailed: primarySnap?.settingsReadIssuePresent ?? false
        )

        var modelOptionsByEnv: [String: [TerminalLauncherModelOption]] = [:]
        for envID in state.order {
            let choices = frames.botSettings.snapshot(for: envID).modelChoices
            modelOptionsByEnv[envID] = choices.enumerated().map { idx, choice in
                TerminalLauncherModelOption(
                    selection: TerminalLauncherModelSelection(
                        instanceId: choice.instanceID,
                        model: choice.model
                    ),
                    isDefault: idx == 0,
                    isUnavailable: false
                )
            }
        }

        var listedTerminals: [String: [String]] = [:]
        for session in allCachedTerminalSessions() {
            let key = TerminalLauncherSnapshot.threadKey(environmentId: session.environmentID, threadId: session.threadID)
            listedTerminals[key, default: []].append(session.sessionID)
        }

        return TerminalLauncherSnapshot(
            machines: machines,
            threads: threads,
            executionConfig: executionConfig,
            modelOptionsByEnvironmentId: modelOptionsByEnv,
            listedTerminalIdsByThreadKey: listedTerminals
        )
    }

    public func createTerminalBackingThread(_ request: CreateTerminalBackingThreadRequest) async throws -> String {
        let envID = try resolveEnvironmentID(explicit: request.environmentId)
        var payload: [String: Any] = [
            "kind": "user",
            "projectId": request.projectId,
            "title": request.title,
            "modelSelection": [
                "instanceId": request.modelSelection.instanceId,
                "model": request.modelSelection.model,
            ],
            "runtimeMode": request.runtimeMode,
            "interactionMode": request.interactionMode,
        ]
        let trimmedWorktree = request.worktreePath?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let trimmedBranch = request.branch?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        if !trimmedWorktree.isEmpty {
            var strategy: [String: Any] = [
                "type": "existing_worktree",
                "worktreePath": trimmedWorktree,
            ]
            if !trimmedBranch.isEmpty { strategy["branch"] = trimmedBranch }
            payload["workspaceStrategy"] = strategy
        } else if !trimmedBranch.isEmpty {
            payload["workspaceStrategy"] = [
                "type": "root",
                "branch": trimmedBranch,
            ]
        }
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "start_thread",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw)
        if let createdID = (root?["threadId"] as? String)
            ?? ((root?["thread"] as? [String: Any])?["threadId"] as? String),
           !createdID.isEmpty {
            return createdID
        }
        return request.threadId
    }
}
