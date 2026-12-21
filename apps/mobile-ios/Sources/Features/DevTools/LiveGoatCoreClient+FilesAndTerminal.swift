import Foundation

/// Live `FilesScope` (Files browser & file viewer) bindings on `LiveGoatCoreClient`.
/// Terminal routing and session operations live in `LiveGoatCoreClient+FilesAndTerminalRouting.swift`
/// and `LiveGoatCoreClient+FilesAndTerminalSessions.swift`.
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
           let meta = frames.threadCardMetadata(
               environmentID: envID,
               rawThreadID: rawThreadID,
               remoteMachineNodeID: remoteMachine?.nodeID
           ),
           let root = meta.workspaceRoot?.trimmingCharacters(in: .whitespacesAndNewlines),
           !root.isEmpty {
            return (envID, root, rawThreadID, remoteMachine)
        }
        if let rawThreadID, !rawThreadID.isEmpty {
            let logicalEnv = remoteMachine?.nodeID ?? envID
            let canonicalScoped = HostScopedThreadID.format(environmentID: logicalEnv, threadID: rawThreadID)
            if let threadRoot = frames.liveThreads()
                .first(where: { $0.id == canonicalScoped })?
                .projectWorkspaceRoot?
                .trimmingCharacters(in: .whitespacesAndNewlines),
               !threadRoot.isEmpty {
                return (envID, threadRoot, rawThreadID, remoteMachine)
            }
        }
        if let projectID = scope.projectId?.trimmingCharacters(in: .whitespacesAndNewlines), !projectID.isEmpty,
           let project = frames.catalog.liveProjects(environmentID: remoteMachine?.nodeID ?? envID).first(where: { $0.id == projectID }) {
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
}
