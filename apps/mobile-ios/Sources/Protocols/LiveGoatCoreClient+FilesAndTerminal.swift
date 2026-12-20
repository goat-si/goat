import Foundation

/// Live `FilesScope` (Files browser & file viewer) and Terminal (`subscribeTerminalOutput`,
/// `terminalAccess`, `openTerminal`, `resizeTerminal`, `runTerminalProjectScript`,
/// `loadTerminalLauncherSnapshot`, `createTerminalBackingThread`) bindings on `LiveGoatCoreClient`.
extension LiveGoatCoreClient {
    // MARK: - FilesScope Resolution

    private func resolveFilesScopeTarget(
        _ scope: FilesScope
    ) throws -> (envID: String, cwd: String, rawThreadID: String?, remoteMachine: RemoteMachineWireTarget?) {
        let explicitEnv = scope.environmentId.trimmingCharacters(in: .whitespacesAndNewlines)
        let scopedThread = scope.threadId?.trimmingCharacters(in: .whitespacesAndNewlines)
        let envID: String
        var rawThreadID: String?
        var remoteMachine: RemoteMachineWireTarget?

        if let scopedThread, !scopedThread.isEmpty {
            let parsedEnv = HostScopedThreadID.environmentID(from: scopedThread)
            let candidateEnv = explicitEnv.isEmpty ? parsedEnv : explicitEnv
            let raw = HostScopedThreadID.rawThreadID(from: scopedThread)
            let resolved = try resolveTerminalRouteTarget(
                explicitEnvironmentID: candidateEnv,
                scopedOrRawThreadID: scopedThread
            )
            envID = resolved.transportEnvironmentID
            rawThreadID = resolved.wireThreadID.isEmpty ? raw : resolved.wireThreadID
            remoteMachine = resolved.remoteMachine
        } else if !explicitEnv.isEmpty,
                  let remoteKey = TerminalLauncherLogic.parseRemoteMachineKey(explicitEnv) {
            envID = try resolveEnvironmentID(explicit: remoteKey.environmentId)
            let peerLabel = frames.catalog.fleetPeer(
                nodeID: remoteKey.nodeId,
                connectedTransports: Set(connectedEnvironmentIDs())
            )?.label ?? remoteKey.nodeId
            remoteMachine = RemoteMachineWireTarget(nodeID: remoteKey.nodeId, name: peerLabel)
            rawThreadID = nil
        } else {
            envID = try resolveEnvironmentID(explicit: explicitEnv.isEmpty ? nil : explicitEnv)
            rawThreadID = nil
        }

        let explicitCwd = scope.cwd?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        if !explicitCwd.isEmpty {
            return (envID, explicitCwd, rawThreadID, remoteMachine)
        }
        if let rawThreadID, !rawThreadID.isEmpty,
           let meta = frames.threadCardMetadata(environmentID: envID, rawThreadID: rawThreadID),
           let root = meta.workspaceRoot?.trimmingCharacters(in: .whitespacesAndNewlines),
           !root.isEmpty {
            return (envID, root, rawThreadID, remoteMachine)
        }
        if let projectID = scope.projectId?.trimmingCharacters(in: .whitespacesAndNewlines), !projectID.isEmpty,
           let project = frames.catalog.liveProjects(environmentID: envID).first(where: { $0.id == projectID }) {
            let root = project.workspaceRoot.trimmingCharacters(in: .whitespacesAndNewlines)
            if !root.isEmpty {
                return (envID, root, rawThreadID, remoteMachine)
            }
        }
        return (envID, ".", rawThreadID, remoteMachine)
    }

    // MARK: - Files Host Operations (`FilesScope`)

    public func canReadFiles(scope: FilesScope) async throws -> Bool {
        let (envID, _, _, _) = try resolveFilesScopeTarget(scope)
        guard (try? requireAttachedSocket(for: envID)) != nil else { return false }
        let snap = frames.botSettings.snapshot(for: envID)
        guard snap.phoneHelloReceived else { return false }
        guard let scopes = snap.scopes else { return true }
        return scopes.contains("filesystem:read")
    }

    public func canWriteFiles(scope: FilesScope) async throws -> Bool {
        let (envID, _, rawThreadID, _) = try resolveFilesScopeTarget(scope)
        // P1-23: `workspace_create_directory` requires a thread workspace (`client_frame_workspace_turns.rs:246-265`),
        // and Add Project's `create_directory` rejects every Git repo with `protected_location`. Match RN
        // `useWorkspaceNewFolder.tsx:50`: never offer folder creation on project-only scopes without a thread.
        guard let rawThreadID, !rawThreadID.isEmpty else { return false }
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
        remoteMachine: RemoteMachineWireTarget?,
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
        if let remoteMachine {
            payload["machine"] = remoteMachine.wireObject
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
        let (envID, cwd, rawThreadID, remoteMachine) = try resolveFilesScopeTarget(scope)
        let key = LiveFileTreeCache.scopeKey(environmentID: envID, cwd: cwd, rawThreadID: rawThreadID)
        let fetched = try await fetchWorkspaceDirectoryEntries(
            envID: envID,
            cwd: cwd,
            rawThreadID: rawThreadID,
            remoteMachine: remoteMachine,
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
        let (envID, cwd, rawThreadID, remoteMachine) = try resolveFilesScopeTarget(scope)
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
                remoteMachine: remoteMachine,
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
            remoteMachine: remoteMachine,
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
        let (envID, cwd, rawThreadID, remoteMachine) = try resolveFilesScopeTarget(scope)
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
        if let remoteMachine {
            payload["machine"] = remoteMachine.wireObject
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
        let (envID, cwd, rawThreadID, remoteMachine) = try resolveFilesScopeTarget(scope)
        let trimmed = path.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            throw GoatFolderRefusal(reason: "invalid_name", message: "Folder name cannot be empty.")
        }
        // P1-23: Never fall back to Add Project's `create_directory` inside the Files browser — the host
        // explicitly refuses `create_directory` with `protected_location` inside every Git repository.
        guard let rawThreadID, !rawThreadID.isEmpty else {
            throw GoatFolderRefusal(
                reason: "not_available",
                message: "Folders can only be created inside a thread workspace."
            )
        }
        var payload: [String: Any] = [
            "cwd": cwd,
            "threadId": rawThreadID,
            "relativePath": trimmed,
        ]
        if let remoteMachine {
            payload["machine"] = remoteMachine.wireObject
        }
        do {
            _ = try await performCanonicalRPCWithStructuredError(
                environmentID: envID,
                method: "workspace_create_directory",
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
                clientRequestID: UUID().uuidString
            )
        } catch let structured as LiveStructuredRPCError {
            throw GoatFolderRefusal(
                reason: structured.reason.isEmpty ? "create_directory_failed" : structured.reason,
                message: structured.message
            )
        }
    }

    public func loadFileContent(scope: FilesScope, path: String) async throws -> GoatFileContent {
        let (envID, cwd, rawThreadID, remoteMachine) = try resolveFilesScopeTarget(scope)
        var payload: [String: Any] = [
            "cwd": cwd,
            "relativePath": path,
        ]
        if let rawThreadID, !rawThreadID.isEmpty {
            payload["threadId"] = rawThreadID
        }
        if let remoteMachine {
            payload["machine"] = remoteMachine.wireObject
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
        try await fileAssetURL(scope: scope, path: path, imageCache: .shared)
    }

    func fileAssetURL(scope: FilesScope, path: String, imageCache: GoatImageCache) async throws -> URL {
        let (envID, cwd, rawThreadID, remoteMachine) = try resolveFilesScopeTarget(scope)
        var payload: [String: Any] = [
            "cwd": cwd,
            "relativePath": path,
        ]
        if let rawThreadID, !rawThreadID.isEmpty {
            payload["threadId"] = rawThreadID
        }
        if let remoteMachine {
            payload["machine"] = remoteMachine.wireObject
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
        let presentation = FilePresentation(path: path, line: nil)

        // PAR-03: Stream video and audio workspace assets over Rust PenHttpMedia Range 206 proxy
        // routes so AVPlayer starts immediately and seeks smoothly without full-blob buffering/OOM.
        if (presentation.isVideo || presentation.isAudio),
           let proxyBridge = bridge as? any PenMediaProxyBridgeProtocol {
            return try await registerManagedMediaProxyRoute(
                using: proxyBridge,
                environmentID: envID,
                request: httpReq
            )
        }

        // RS-4: Delegate raster image persistence, atomic `.part` publish, LRU/size quotas, and
        // 7-day TTL to Rust `PenMediaDiskCache`.
        if presentation.isImage && !presentation.isSVG {
            if imageCache.diskCache != nil {
                let entry = try await fetchPenMediaIntoDiskCache(
                    environmentID: envID,
                    request: httpReq,
                    preferredKind: .image,
                    maxBytes: GoatMediaDiskCacheConfig.defaultMaxImageBytes,
                    fallbackContentType: "application/octet-stream",
                    imageCache: imageCache
                )
                return URL(fileURLWithPath: entry.filePath)
            }
            if let proxyBridge = bridge as? any PenMediaProxyBridgeProtocol {
                return try await registerManagedMediaProxyRoute(
                    using: proxyBridge,
                    environmentID: envID,
                    request: httpReq
                )
            }
        }

        // Sandboxed single-file download for HTML/PDF/SVG previews (or test doubles without proxy/disk cache).
        let ext = URL(fileURLWithPath: path).pathExtension
        let fileName = ext.isEmpty ? "asset-\(UUID().uuidString)" : "asset-\(UUID().uuidString).\(ext)"
        let assetDir = FileManager.default.temporaryDirectory.appendingPathComponent("goat-workspace-assets", isDirectory: true)
        try FileManager.default.createDirectory(at: assetDir, withIntermediateDirectories: true)
        let dest = assetDir.appendingPathComponent(fileName)
        if let proxyBridge = bridge as? any PenMediaProxyBridgeProtocol {
            do {
                let sinkResp = try await proxyBridge.penHttpFetchToFile(
                    request: httpReq,
                    sinkPath: dest.path,
                    maxBytes: 50 * 1024 * 1024
                )
                guard (200..<300).contains(sinkResp.status) else {
                    try? FileManager.default.removeItem(at: dest)
                    throw GoatCoreError.rpcFailure(message: "Could not download file asset (HTTP \(sinkResp.status)).")
                }
                return dest
            } catch {
                try? FileManager.default.removeItem(at: dest)
                throw error
            }
        }
        let binary = try await bridge.penHttpFetchData(request: httpReq, maxBytes: 50 * 1024 * 1024)
        guard (200..<300).contains(binary.status) else {
            throw GoatCoreError.rpcFailure(message: "Could not download file asset (HTTP \(binary.status)).")
        }
        try binary.data.write(to: dest, options: .atomic)
        return dest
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

    // MARK: - Terminal Route & Session Resolution (`P0-11`, `P0-12`, `P1-14`)

    struct LiveTerminalRouteTarget: Sendable, Equatable {
        let transportEnvironmentID: String
        let wireThreadID: String
        let fullThreadID: String
        let remoteMachine: RemoteMachineWireTarget?
    }

    struct LiveResolvedStoredTerminalTarget: Sendable {
        let transportEnvironmentID: String
        let wireThreadID: String?
        let fullThreadID: String
        let rawTerminalID: String
        let remoteMachine: RemoteMachineWireTarget?
        let existing: LiveStoredTerminalSession?
    }

    static func parseRemoteThreadID(_ value: String) -> (nodeID: String, rawThreadID: String)? {
        guard value.hasPrefix("goat2-remote:") else { return nil }
        let rest = value.dropFirst("goat2-remote:".count)
        guard let colon = rest.firstIndex(of: ":") else { return nil }
        let rawNode = String(rest[..<colon])
        let nodeID = rawNode.removingPercentEncoding ?? rawNode
        let inner = String(rest[rest.index(after: colon)...])
        guard !nodeID.isEmpty, !inner.isEmpty else { return nil }
        return (nodeID, inner)
    }

    func resolveRemotePeerName(nodeID: String, connectedTransports: Set<String>) -> String {
        if let peer = frames.catalog.fleetPeer(nodeID: nodeID, connectedTransports: connectedTransports),
           !peer.label.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            return peer.label
        }
        if let directName = lock.withLock({ pairedMachines[nodeID]?.displayName }),
           !directName.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            return directName
        }
        if let pairedName = lock.withLock({ pairedMachines.values.first(where: { $0.nodeID == nodeID })?.displayName }),
           !pairedName.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            return pairedName
        }
        return nodeID
    }

    func resolveTerminalRouteTarget(
        explicitEnvironmentID: String?,
        scopedOrRawThreadID: String?
    ) throws -> LiveTerminalRouteTarget {
        let connected = Set(connectedEnvironmentIDs())
        let trimmedExplicit = explicitEnvironmentID?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let trimmedThread = scopedOrRawThreadID?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""

        // 1. Extract optional `HostScopedThreadID` (`"<env>::<thread>"`) and optional fleet remote key.
        let parsedScoped = trimmedThread.isEmpty ? nil : HostScopedThreadID.parse(trimmedThread)
        var candidateEnv = !trimmedExplicit.isEmpty ? trimmedExplicit : (parsedScoped?.environmentID ?? "")
        var rawThread = parsedScoped?.threadID ?? trimmedThread
        var explicitRemoteNodeID: String?

        if let remoteKey = TerminalLauncherLogic.parseRemoteMachineKey(candidateEnv) {
            candidateEnv = remoteKey.environmentId
            explicitRemoteNodeID = remoteKey.nodeId
        }

        // 2. Check lifecycle record first for authoritative remote relay routing (`transportEnvironmentID` + `remoteMachineNodeID`).
        if !trimmedThread.isEmpty {
            let scopedLookup = parsedScoped != nil
                ? trimmedThread
                : (!candidateEnv.isEmpty ? HostScopedThreadID.format(environmentID: candidateEnv, threadID: rawThread) : trimmedThread)
            if let rec = frames.threadList.lifecycleRecord(forScopedID: scopedLookup)
                ?? frames.threadList.lifecycleRecord(forScopedID: trimmedThread),
               let remoteNode = rec.remoteMachineNodeID {
                let name = rec.remoteMachineName ?? resolveRemotePeerName(nodeID: remoteNode, connectedTransports: connected)
                let innerThread = Self.parseRemoteThreadID(rec.rawThreadID)?.rawThreadID ?? rec.rawThreadID
                return LiveTerminalRouteTarget(
                    transportEnvironmentID: rec.transportEnvironmentID,
                    wireThreadID: innerThread,
                    fullThreadID: "goat2-remote:\(remoteNode):\(innerThread)",
                    remoteMachine: RemoteMachineWireTarget(nodeID: remoteNode, name: name)
                )
            }
        }

        // 3. Check explicit `"goat2-remote:<node>:<raw>"` thread prefix.
        if let remote = Self.parseRemoteThreadID(rawThread) {
            let transportEnv: String
            if !candidateEnv.isEmpty, lock.withLock({ pairedMachines[candidateEnv] != nil }) {
                transportEnv = candidateEnv
            } else if let peer = frames.catalog.fleetPeer(nodeID: remote.nodeID, connectedTransports: connected) {
                transportEnv = peer.transportEnvironmentID
            } else {
                transportEnv = try resolveEnvironmentID(explicit: candidateEnv.isEmpty ? nil : candidateEnv)
            }
            let name = resolveRemotePeerName(nodeID: remote.nodeID, connectedTransports: connected)
            return LiveTerminalRouteTarget(
                transportEnvironmentID: transportEnv,
                wireThreadID: remote.rawThreadID,
                fullThreadID: "goat2-remote:\(remote.nodeID):\(remote.rawThreadID)",
                remoteMachine: RemoteMachineWireTarget(nodeID: remote.nodeID, name: name)
            )
        }

        // 4. Explicit remote key (`goat2-fleet-remote:<transport>:<node>`) or unpaired Fleet peer `nodeID`.
        if let remoteNode = explicitRemoteNodeID {
            let transportEnv = try resolveEnvironmentID(explicit: candidateEnv.isEmpty ? nil : candidateEnv)
            let name = resolveRemotePeerName(nodeID: remoteNode, connectedTransports: connected)
            let fullID = rawThread.isEmpty ? "" : "goat2-remote:\(remoteNode):\(rawThread)"
            return LiveTerminalRouteTarget(
                transportEnvironmentID: transportEnv,
                wireThreadID: rawThread,
                fullThreadID: fullID,
                remoteMachine: RemoteMachineWireTarget(nodeID: remoteNode, name: name)
            )
        }

        if !candidateEnv.isEmpty,
           lock.withLock({ pairedMachines[candidateEnv] == nil }),
           let peer = frames.catalog.fleetPeer(nodeID: candidateEnv, connectedTransports: connected) {
            let fullID = rawThread.isEmpty ? "" : "goat2-remote:\(peer.nodeID):\(rawThread)"
            return LiveTerminalRouteTarget(
                transportEnvironmentID: peer.transportEnvironmentID,
                wireThreadID: rawThread,
                fullThreadID: fullID,
                remoteMachine: RemoteMachineWireTarget(nodeID: peer.nodeID, name: peer.label)
            )
        }

        let transportEnv = try resolveEnvironmentID(explicit: candidateEnv.isEmpty ? nil : candidateEnv)
        if rawThread.isEmpty, !trimmedThread.isEmpty {
            rawThread = HostScopedThreadID.rawThreadID(from: trimmedThread)
        }
        return LiveTerminalRouteTarget(
            transportEnvironmentID: transportEnv,
            wireThreadID: rawThread,
            fullThreadID: rawThread,
            remoteMachine: nil
        )
    }

    func resolveStoredTerminalTarget(sessionID: String) throws -> LiveResolvedStoredTerminalTarget {
        let preferredEnv = lock.withLock { activeMachineID }
        if let stored = frames.botSettings.terminalSessions.lookup(
            sessionID: sessionID,
            preferredEnvironmentID: preferredEnv
        ) {
            return LiveResolvedStoredTerminalTarget(
                transportEnvironmentID: stored.transportEnvironmentID,
                wireThreadID: stored.wireThreadID.isEmpty ? nil : stored.wireThreadID,
                fullThreadID: stored.fullThreadID,
                rawTerminalID: stored.rawTerminalID,
                remoteMachine: stored.remoteMachine,
                existing: stored
            )
        }
        if let decoded = LiveTerminalSessionID.decode(sessionID) {
            let connected = Set(connectedEnvironmentIDs())
            let remoteMachine: RemoteMachineWireTarget? = decoded.remoteNodeID.map { nodeID in
                RemoteMachineWireTarget(
                    nodeID: nodeID,
                    name: resolveRemotePeerName(nodeID: nodeID, connectedTransports: connected)
                )
            }
            return LiveResolvedStoredTerminalTarget(
                transportEnvironmentID: decoded.environmentID,
                wireThreadID: nil,
                fullThreadID: "",
                rawTerminalID: decoded.rawTerminalID,
                remoteMachine: remoteMachine,
                existing: nil
            )
        }
        let legacy = cachedTerminalSession(id: sessionID)
        let envID = try resolveEnvironmentID(explicit: legacy?.environmentID)
        let rawTid = legacy.map { HostScopedThreadID.rawThreadID(from: $0.threadID) }
        return LiveResolvedStoredTerminalTarget(
            transportEnvironmentID: envID,
            wireThreadID: (rawTid?.isEmpty == false) ? rawTid : nil,
            fullThreadID: legacy?.threadID ?? "",
            rawTerminalID: LiveTerminalSessionID.rawTerminalIDValue(from: sessionID),
            remoteMachine: nil,
            existing: nil
        )
    }

    func shouldUseScopedTerminalSessionID(
        transportEnvironmentID: String,
        remoteMachine: RemoteMachineWireTarget?,
        rawTerminalID: String
    ) -> Bool {
        if remoteMachine != nil { return true }
        let pairedCount = lock.withLock { pairedMachines.count }
        if pairedCount > 1 { return true }
        return frames.botSettings.terminalSessions.allEntries().contains {
            $0.rawTerminalID == rawTerminalID
                && ($0.transportEnvironmentID != transportEnvironmentID || $0.remoteMachine != nil)
        }
    }

    func projectStoredTerminalSession(
        _ dict: [String: Any],
        target: LiveTerminalRouteTarget,
        fallbackID: String? = nil,
        fallbackCwd: String? = nil,
        fallbackTitle: String? = nil,
        reconnectGeneration: UInt64 = 1
    ) -> LiveStoredTerminalSession? {
        let nonEmptyString: (Any?) -> String? = { raw in
            guard let text = raw as? String else { return nil }
            let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
            return trimmed.isEmpty ? nil : trimmed
        }
        let candidateRawID = nonEmptyString(dict["terminalId"])
            ?? nonEmptyString(dict["id"])
            ?? nonEmptyString(fallbackID)
        guard let candidateRawID else { return nil }
        let rawID = LiveTerminalSessionID.rawTerminalIDValue(from: candidateRawID)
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
        let wireThread = (dict["threadId"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? target.wireThreadID
        let fullThread: String
        if let remote = target.remoteMachine {
            let inner = Self.parseRemoteThreadID(wireThread)?.rawThreadID ?? wireThread
            fullThread = inner.isEmpty ? target.fullThreadID : "goat2-remote:\(remote.nodeID):\(inner)"
        } else {
            fullThread = wireThread
        }
        let scopedID = shouldUseScopedTerminalSessionID(
            transportEnvironmentID: target.transportEnvironmentID,
            remoteMachine: target.remoteMachine,
            rawTerminalID: rawID
        )
            ? LiveTerminalSessionID.encode(
                environmentID: target.transportEnvironmentID,
                remoteNodeID: target.remoteMachine?.nodeID,
                rawTerminalID: rawID
            )
            : rawID
        let item = TerminalSessionItem(
            sessionID: scopedID,
            environmentID: target.transportEnvironmentID,
            threadID: fullThread,
            cwd: (dict["cwd"] as? String) ?? fallbackCwd ?? ".",
            status: status,
            exitCode: dict["exitCode"] as? Int,
            dimensions: TerminalDimensions(
                cols: (dict["cols"] as? Int) ?? 80,
                rows: (dict["rows"] as? Int) ?? 24
            ),
            metadata: TerminalMetadata(
                title: (dict["title"] as? String) ?? fallbackTitle ?? "Terminal",
                scrollbackLines: (dict["scrollbackLines"] as? Int) ?? 0
            ),
            reconnectGeneration: reconnectGeneration
        )
        return LiveStoredTerminalSession(
            transportEnvironmentID: target.transportEnvironmentID,
            remoteMachine: target.remoteMachine,
            wireThreadID: Self.parseRemoteThreadID(wireThread)?.rawThreadID ?? wireThread,
            fullThreadID: fullThread,
            rawTerminalID: rawID,
            item: item
        )
    }

    static func resolveLiveClient(
        from client: any GoatCoreClientProtocol
    ) async -> LiveGoatCoreClient? {
        if let live = client as? LiveGoatCoreClient {
            return live
        }
        if let gated = client as? CutoverGatedGoatCoreClient {
            return try? await gated.gated("subscribeTerminalEvents") { underlying in
                if let live = underlying as? LiveGoatCoreClient { return live }
                if let deferred = underlying as? DeferredLiveGoatCoreClient {
                    return (deferred.resolvedClientIfReady() ?? deferred.resolveForPenPairing()) as? LiveGoatCoreClient
                }
                return nil
            }
        }
        if let deferred = client as? DeferredLiveGoatCoreClient {
            return (deferred.resolvedClientIfReady() ?? deferred.resolveForPenPairing()) as? LiveGoatCoreClient
        }
        return nil
    }

    // MARK: - Terminal Host Operations (s6b / s6t)

    public func terminalAccess(environmentID: String) async throws -> TerminalAccess {
        let target = try resolveTerminalRouteTarget(
            explicitEnvironmentID: environmentID.isEmpty ? nil : environmentID,
            scopedOrRawThreadID: nil
        )
        let envID = target.transportEnvironmentID
        _ = try requireAttachedSocket(for: envID)
        let snap = frames.botSettings.snapshot(for: envID)
        let scopes = snap.scopes
        let canRead = scopes.map { $0.contains("terminal:read") || $0.contains("terminal:operate") } ?? true
        let canOperate = scopes.map { $0.contains("terminal:operate") } ?? true
        return TerminalAccess(canRead: canRead, canOperate: canOperate, isMac: snap.hostPlatformIsMac)
    }

    private func buildSubscribeTerminalFrame(
        subID: String,
        target: LiveResolvedStoredTerminalTarget,
        resume: Bool
    ) -> [String: Any] {
        let cols = target.existing?.item.dimensions.cols ?? 80
        let rows = target.existing?.item.dimensions.rows ?? 24
        var frame: [String: Any] = [
            "type": "subscribe_terminal",
            "subId": subID,
            "terminalId": target.rawTerminalID,
            "cols": cols,
            "rows": rows,
            "resizeNotifications": true,
        ]
        if let wireThreadID = target.wireThreadID, !wireThreadID.isEmpty {
            frame["threadId"] = wireThreadID
        }
        if let remoteMachine = target.remoteMachine {
            frame["machine"] = remoteMachine.wireObject
        }
        // Only send `after` when resuming an existing mounted view after a transport drop
        // (`terminalMethods.ts:390-393`, `output.rs:384-403`). A fresh attach omits `after`
        // so the host replays the scrollback buffer into a newly created terminal surface.
        if resume,
           let cursor = frames.botSettings.terminalOutput.savedCursor(
               environmentID: target.transportEnvironmentID,
               remoteNodeID: target.remoteMachine?.nodeID,
               rawTerminalID: target.rawTerminalID
           ) {
            frame["after"] = [
                "epoch": cursor.epoch,
                "position": cursor.byteOffset,
            ]
        }
        return frame
    }

    private func sendTerminalUnsubscribe(environmentID: String, socketID: String, subID: String) {
        let activeSocket = (try? requireAttachedSocket(for: environmentID)) ?? socketID
        let unsubJSON = LiveGoatCoreClientProjections.encodeJSON([
            "type": "unsubscribe",
            "subId": subID,
        ])
        try? bridge.sendRawText(socketID: activeSocket, text: unsubJSON)
    }

    public func subscribeTerminalOutput(sessionID: String) async throws -> AsyncThrowingStream<Data, any Error> {
        let target = try resolveStoredTerminalTarget(sessionID: sessionID)
        let envID = target.transportEnvironmentID
        let socketID = try requireAttachedSocket(for: envID)
        let subID = "sub-term-\(UUID().uuidString)"
        let frame = buildSubscribeTerminalFrame(subID: subID, target: target, resume: false)
        let stream = frames.botSettings.terminalOutput.subscribeData(
            subID: subID,
            environmentID: envID,
            remoteNodeID: target.remoteMachine?.nodeID,
            rawTerminalID: target.rawTerminalID,
            onCancel: { [weak self] in
                self?.sendTerminalUnsubscribe(environmentID: envID, socketID: socketID, subID: subID)
            }
        )
        do {
            try bridge.sendRawText(socketID: socketID, text: LiveGoatCoreClientProjections.encodeJSON(frame))
        } catch {
            frames.botSettings.terminalOutput.cancelSubscriptionWithoutClearingCursor(subID: subID)
            throw error
        }
        return stream
    }

    func subscribeTerminalEvents(
        sessionID: String,
        resume: Bool = false
    ) async throws -> AsyncThrowingStream<LiveTerminalStreamEvent, any Error> {
        let target = try resolveStoredTerminalTarget(sessionID: sessionID)
        let envID = target.transportEnvironmentID
        let socketID = try requireAttachedSocket(for: envID)
        let subID = "sub-term-\(UUID().uuidString)"
        let frame = buildSubscribeTerminalFrame(subID: subID, target: target, resume: resume)
        let stream = frames.botSettings.terminalOutput.subscribeEvents(
            subID: subID,
            environmentID: envID,
            remoteNodeID: target.remoteMachine?.nodeID,
            rawTerminalID: target.rawTerminalID,
            onCancel: { [weak self] in
                self?.sendTerminalUnsubscribe(environmentID: envID, socketID: socketID, subID: subID)
            }
        )
        do {
            try bridge.sendRawText(socketID: socketID, text: LiveGoatCoreClientProjections.encodeJSON(frame))
        } catch {
            frames.botSettings.terminalOutput.cancelSubscriptionWithoutClearingCursor(subID: subID)
            throw error
        }
        return stream
    }

    public func openTerminal(threadID: String?, terminalID: String) async throws -> TerminalSnapshot {
        let snapshot = try await loadTerminalSnapshot(threadID: threadID)
        let rawRequested = LiveTerminalSessionID.rawTerminalIDValue(from: terminalID)
        if let matched = snapshot.sessions.first(where: {
            $0.sessionID == terminalID || LiveTerminalSessionID.rawTerminalIDValue(from: $0.sessionID) == rawRequested
        }) {
            return TerminalSnapshot(
                revision: snapshot.revision,
                activeSessionID: matched.sessionID,
                sessions: snapshot.sessions
            )
        }
        let created = try await createTerminalSession(threadID: threadID, cwd: nil, title: rawRequested)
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
        let target = try resolveTerminalRouteTarget(
            explicitEnvironmentID: environmentID.isEmpty ? nil : environmentID,
            scopedOrRawThreadID: threadID
        )
        var payload: [String: Any] = [
            "threadId": target.wireThreadID,
            "cols": 80,
            "rows": 24,
        ]
        if let cwd, !cwd.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            payload["cwd"] = cwd
        }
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
        let termObj = (root["terminal"] as? [String: Any]) ?? root
        guard let stored = projectStoredTerminalSession(
            termObj,
            target: target,
            fallbackID: LiveTerminalSessionID.rawTerminalIDValue(from: terminalID),
            fallbackCwd: cwd,
            fallbackTitle: "Terminal"
        ) else {
            throw GoatCoreError.rpcFailure(message: "Host did not return a terminal summary.")
        }
        frames.botSettings.terminalSessions.upsert(stored)
        rememberTerminalSessions([stored.item])
        notifyTerminalsChanged()
        if let initialInput, !initialInput.isEmpty {
            _ = try await sendTerminalInput(sessionID: stored.item.sessionID, input: initialInput)
        }
        let sessions = frames.botSettings.terminalSessions.allEntries()
            .filter { $0.transportEnvironmentID == target.transportEnvironmentID && $0.remoteMachine?.nodeID == target.remoteMachine?.nodeID && $0.wireThreadID == target.wireThreadID }
            .map(\.item)
        return TerminalSnapshot(
            revision: 1,
            activeSessionID: stored.item.sessionID,
            sessions: sessions.isEmpty ? [stored.item] : sessions
        )
    }

    public func resizeTerminal(sessionID: String, cols: Int, rows: Int) async throws -> TerminalSessionItem {
        let clampedCols = max(1, min(1000, cols))
        let clampedRows = max(1, min(500, rows))
        let target = try resolveStoredTerminalTarget(sessionID: sessionID)
        var frame: [String: Any] = [
            "type": "terminal_resize",
            "terminalId": target.rawTerminalID,
            "cols": clampedCols,
            "rows": clampedRows,
        ]
        if let wireThreadID = target.wireThreadID, !wireThreadID.isEmpty {
            frame["threadId"] = wireThreadID
        }
        if let remoteMachine = target.remoteMachine {
            frame["machine"] = remoteMachine.wireObject
        }
        try sendFireAndForgetFrame(
            environmentID: target.transportEnvironmentID,
            frameJSON: LiveGoatCoreClientProjections.encodeJSON(frame)
        )
        if let updated = frames.botSettings.terminalSessions.updateDimensions(
            transportEnvironmentID: target.transportEnvironmentID,
            remoteNodeID: target.remoteMachine?.nodeID,
            rawTerminalID: target.rawTerminalID,
            cols: clampedCols,
            rows: clampedRows
        ) {
            rememberTerminalSessions([updated.item])
            return updated.item
        }
        let existing = target.existing?.item
        let updatedItem = TerminalSessionItem(
            sessionID: existing?.sessionID ?? sessionID,
            environmentID: target.transportEnvironmentID,
            threadID: target.fullThreadID,
            cwd: existing?.cwd ?? ".",
            status: existing?.status ?? .running,
            exitCode: existing?.exitCode,
            dimensions: TerminalDimensions(cols: clampedCols, rows: clampedRows),
            metadata: existing?.metadata ?? TerminalMetadata(title: "Terminal", scrollbackLines: 0),
            reconnectGeneration: existing?.reconnectGeneration ?? 1,
            cursor: existing?.cursor ?? TerminalCursor(),
            outputLines: existing?.outputLines ?? []
        )
        rememberTerminalSessions([updatedItem])
        return updatedItem
    }

    public func runTerminalProjectScript(threadID: String?, scriptID: String) async throws -> TerminalSnapshot {
        let target = try resolveTerminalRouteTarget(
            explicitEnvironmentID: nil,
            scopedOrRawThreadID: threadID
        )
        let envID = target.transportEnvironmentID
        let meta = frames.threadCardMetadata(environmentID: envID, rawThreadID: target.fullThreadID)
            ?? frames.threadCardMetadata(environmentID: envID, rawThreadID: target.wireThreadID)
        guard let script = frames.botSettings.runtimeStore.projectScript(
            environmentID: envID,
            projectID: meta?.projectID,
            scriptID: scriptID
        ) else {
            throw GoatCoreError.rpcFailure(message: "Project script '\(scriptID)' is not configured on this computer.")
        }
        var payload: [String: Any] = [
            "threadId": target.wireThreadID,
            "cols": 80,
            "rows": 24,
            "shell": ["/bin/sh", "-lc", script.command],
        ]
        if let cwd = meta?.workspaceRoot, !cwd.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            payload["cwd"] = cwd
        }
        if let remoteMachine = target.remoteMachine {
            payload["machine"] = remoteMachine.wireObject
        }
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "terminal_open",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let termObj = (root["terminal"] as? [String: Any]) ?? root
        guard let stored = projectStoredTerminalSession(
            termObj,
            target: target,
            fallbackID: "term-\(UUID().uuidString)",
            fallbackCwd: meta?.workspaceRoot,
            fallbackTitle: script.name
        ) else {
            throw GoatCoreError.rpcFailure(message: "Host did not return a terminal summary.")
        }
        frames.botSettings.terminalSessions.upsert(stored)
        rememberTerminalSessions([stored.item])
        notifyTerminalsChanged()
        let all = frames.botSettings.terminalSessions.allEntries()
            .filter { $0.transportEnvironmentID == envID && $0.remoteMachine?.nodeID == target.remoteMachine?.nodeID }
            .map(\.item)
        return TerminalSnapshot(
            revision: 1,
            activeSessionID: stored.item.sessionID,
            sessions: all.isEmpty ? [stored.item] : all
        )
    }

    public func loadTerminalLauncherSnapshot() async throws -> TerminalLauncherSnapshot {
        let state: (order: [String], records: [String: PersistedPairedMachineRecord], statuses: [String: MachineConnectionStatus], active: String?, connected: Set<String>) = lock.withLock {
            (machineOrder, pairedMachines, connectionStatusByEnv, activeMachineID, Set(socketIDByEnv.keys))
        }
        var pairedNodeIDs = Set<String>()
        var machines: [TerminalLauncherMachineInfo] = state.order.compactMap { envID in
            guard let record = state.records[envID] else { return nil }
            pairedNodeIDs.insert(envID)
            pairedNodeIDs.insert(record.nodeID)
            let status = state.statuses[envID] ?? .offline
            let awake = status == .online || status == .degraded
            let snap = frames.botSettings.snapshot(for: envID)
            let canOperate = snap.scopes.map { $0.contains("terminal:operate") } ?? true
            return TerminalLauncherMachineInfo(
                id: envID,
                nodeId: envID,
                label: frames.hostLabel(for: envID) ?? record.displayName,
                transportEnvironmentId: envID,
                isAwake: awake,
                canOperateTerminal: canOperate
            )
        }

        // P1-14: Include Fleet remote peers relayed through connected paired hosts.
        var seenRemoteKeys = Set<String>()
        for peer in frames.catalog.liveFleetPeers(connectedTransports: state.connected) {
            guard !peer.isHidden, peer.isEnabled, !pairedNodeIDs.contains(peer.nodeID) else { continue }
            let remoteKey = TerminalLauncherLogic.remoteMachineKey(
                environmentId: peer.transportEnvironmentID,
                nodeId: peer.nodeID
            )
            guard seenRemoteKeys.insert(remoteKey).inserted else { continue }
            let transportStatus = state.statuses[peer.transportEnvironmentID] ?? .offline
            let transportAwake = transportStatus == .online || transportStatus == .degraded
            let snap = frames.botSettings.snapshot(for: peer.transportEnvironmentID)
            let canOperate = snap.scopes.map { $0.contains("terminal:operate") } ?? true
            machines.append(
                TerminalLauncherMachineInfo(
                    id: remoteKey,
                    nodeId: peer.nodeID,
                    label: peer.label,
                    transportEnvironmentId: peer.transportEnvironmentID,
                    isAwake: transportAwake && peer.isOnline,
                    canOperateTerminal: canOperate
                )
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
            let lifecycle = frames.threadList.lifecycleRecord(forScopedID: thread.id)
            let remoteFromPrefix = Self.parseRemoteThreadID(rawID)
            let fleetFallbackPeer: LiveFleetPeerRecord? = (lifecycle?.remoteMachineNodeID == nil && remoteFromPrefix == nil && state.records[envID] == nil)
                ? frames.catalog.fleetPeer(nodeID: envID, connectedTransports: state.connected)
                : nil
            let remoteNodeID = lifecycle?.remoteMachineNodeID ?? remoteFromPrefix?.nodeID ?? fleetFallbackPeer?.nodeID
            let transportEnvID = lifecycle?.transportEnvironmentID ?? fleetFallbackPeer?.transportEnvironmentID ?? envID
            let canonicalThreadID: String
            if let remoteNodeID {
                let inner = remoteFromPrefix?.rawThreadID ?? lifecycle?.rawThreadID ?? rawID
                canonicalThreadID = "goat2-remote:\(remoteNodeID):\(inner)"
            } else {
                canonicalThreadID = rawID
            }
            let meta = frames.threadCardMetadata(environmentID: transportEnvID, rawThreadID: rawID)
                ?? frames.threadCardMetadata(environmentID: envID, rawThreadID: rawID)
            let projRoot = thread.projectID.isEmpty ? nil : projectsByEnv[transportEnvID]?[thread.projectID]
            return TerminalLauncherThreadInfo(
                threadId: canonicalThreadID,
                environmentId: transportEnvID,
                remoteMachineNodeId: remoteNodeID,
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
            localNodeId: primaryID,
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
        for entry in frames.botSettings.terminalSessions.allEntries() {
            let key = TerminalLauncherSnapshot.threadKey(
                environmentId: entry.transportEnvironmentID,
                threadId: entry.fullThreadID
            )
            listedTerminals[key, default: []].append(entry.rawTerminalID)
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
        let target = try resolveTerminalRouteTarget(
            explicitEnvironmentID: request.environmentId,
            scopedOrRawThreadID: nil
        )
        var payload: [String: Any] = [
            "kind": "user",
            "title": request.title,
            "modelSelection": [
                "instanceId": request.modelSelection.instanceId,
                "model": request.modelSelection.model,
            ],
            "runtimeMode": request.runtimeMode,
            "interactionMode": request.interactionMode,
        ]
        // P0-10: Mirror `packages/client-runtime/src/goat2/commandMethod.ts:327-336` (`resolveProjectTarget`):
        // strip `"goat2-folder:"` into `"cwd"` (omitting `"projectId"`, and omitting `"cwd"` when `"~"`),
        // because Rust `start_thread` rejects synthetic `"goat2-folder:..."` projectIds with `project_not_found`.
        let folderPrefix = "goat2-folder:"
        let trimmedProjectID = request.projectId.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmedProjectID.hasPrefix(folderPrefix) {
            let folderCwd = String(trimmedProjectID.dropFirst(folderPrefix.count))
                .trimmingCharacters(in: .whitespacesAndNewlines)
            if !folderCwd.isEmpty && folderCwd != TerminalLauncherLogic.homeFolder {
                payload["cwd"] = folderCwd
            }
        } else if !trimmedProjectID.isEmpty {
            payload["projectId"] = trimmedProjectID
        }
        if let remoteMachine = target.remoteMachine {
            payload["machine"] = remoteMachine.wireObject
        }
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
            environmentID: target.transportEnvironmentID,
            method: "start_thread",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw)
        if let createdID = (root?["threadId"] as? String)
            ?? ((root?["thread"] as? [String: Any])?["threadId"] as? String)
            ?? ((root?["thread"] as? [String: Any])?["id"] as? String),
           !createdID.isEmpty {
            return createdID
        }
        return request.threadId
    }
}
