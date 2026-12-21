import Foundation

// MARK: - LiveGoatCoreClient Notes Hub Relay

extension LiveGoatCoreClient {
    private static let notesRootCwd = "~/.goat/notes"
    private static let maxNoteSubfolders = 32

    /// Canonical standalone Notes Hub RPC method names (`packages/contracts/src/notesRpc.ts` &
    /// Android `LiveNotesHostCalls.kt:422-429`). Guarded by `hasBotNotesWireCollision(for:)` so
    /// native FFI `wire_map.rs` Bot Notes aliases (`list_bot_notes` / `write_bot_notes`) never
    /// hijack standalone Notes calls.
    enum NotesHubRPCMethod {
        static let list = "notes.list"
        static let read = "notes.read"
        static let write = "notes.write"
        static let update = "notes.update"
        static let delete = "notes.delete"
        static let workTargets = "notes.workTargets"
        static let workTargetProjects = "notes.workTargetProjects"
        static let startWork = "notes.startWork"
    }

    private static let botNotesWireCollisions: Set<String> = ["list_bot_notes", "write_bot_notes"]

    func hasBotNotesWireCollision(for method: String) -> Bool {
        let mapped = bridge.canonicalMethodName(method)
        return mapped != method && Self.botNotesWireCollisions.contains(mapped)
    }

    private func performNotesHubRPC(
        environmentID: String,
        method: String,
        params: [String: Any],
        clientRequestID: String = UUID().uuidString
    ) async throws -> (rawJSON: String?, panel: PanelTransportContext) {
        if hasBotNotesWireCollision(for: method) {
            let mapped = bridge.canonicalMethodName(method)
            throw LiveStructuredRPCError(
                reason: "wire_collision",
                message: "Notes hub RPC '\(method)' is blocked because native FFI remaps it to '\(mapped)'."
            )
        }
        let panel = try resolvePanelTransport(for: environmentID)
        _ = try requireAttachedSocket(for: panel.transportEnvironmentID)
        var routedParams = params
        if let remoteMachine = panel.remoteMachine, routedParams["machine"] == nil {
            routedParams["machine"] = remoteMachine.wireObject
        }
        let raw = try await performCanonicalRPCWithStructuredError(
            environmentID: panel.transportEnvironmentID,
            method: method,
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(routedParams),
            clientRequestID: clientRequestID
        )
        return (raw, panel)
    }

    /// True once a connected hub has confirmed live standalone Notes hub RPC writability
    /// AND the current connection has `orchestration:operate` scope.
    public var canEditNotes: Bool {
        guard !hasBotNotesWireCollision(for: NotesHubRPCMethod.write) else { return false }
        return NotesHubCapabilityRegistry.supportedEnvironmentIDs(client: self).contains { envID in
            notesAccessState(environmentID: envID) == .editable
        }
    }

    /// Strict per-environment writability check (`P0-2`): Hub A confirming writable Notes
    /// never leaks edit/delete controls onto a read-only or legacy Hub B.
    public func canEditNotes(environmentID: String) -> Bool {
        notesAccessState(environmentID: environmentID) == .editable
    }

    /// Dynamically derives Notes access state from `(phoneHelloReceived, canOperate, wireBlocked, hostRPCSupport)`
    /// so a delayed `phone_hello` never permanently latches `.connectionReadOnly` (C-Gate R1 P1 #1).
    public func notesAccessState(environmentID: String) -> NotesHubAccessState {
        guard !hasBotNotesWireCollision(for: NotesHubRPCMethod.write) else { return .hostUnsupported }
        let trimmed = environmentID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return .connectionReadOnly }
        let panel = try? resolvePanelTransport(for: trimmed)
        let logicalEnvID = panel?.logicalEnvironmentID
            ?? (try? resolveEnvironmentID(explicit: trimmed))
            ?? trimmed
        let transportEnvID = panel?.transportEnvironmentID ?? logicalEnvID
        return resolvedNotesAccessState(transportEnvID: transportEnvID, logicalEnvID: logicalEnvID)
    }

    private func resolvedNotesAccessState(
        transportEnvID: String,
        logicalEnvID: String
    ) -> NotesHubAccessState {
        if hasBotNotesWireCollision(for: NotesHubRPCMethod.write) {
            return .hostUnsupported
        }
        let botSnap = frames.botSettings.snapshot(for: transportEnvID)
        guard botSnap.phoneHelloReceived else {
            return .checking
        }
        guard botSnap.canOperate(connected: true) else {
            return .connectionReadOnly
        }
        switch NotesHubCapabilityRegistry.hostRPCSupport(client: self, environmentID: logicalEnvID) {
        case .supported:
            return .editable
        case .unsupported:
            return .hostUnsupported
        case nil:
            return .checking
        }
    }

    public var notesOutboxBackend: (any GoatNotesOutboxBackend)? {
        (bridge as? any NativeNotesOutboxBridge)?.notesOutboxBackend
    }

    public var allowsEphemeralNotesOutboxFallback: Bool {
        !UniFFINativeClientBridge.isAvailable
    }

    public func revokeNotesEnvironment(
        environmentID: String,
        reason: GoatRevokedEnvReason,
        nowMs: UInt64? = nil
    ) throws -> GoatRevokedEnvTombstone {
        let tombstone = try GoatNotesOutboxStore.forClient(self).revokeEnv(
            environmentID: environmentID,
            reason: reason,
            nowMs: nowMs
        )
        if tombstone.active {
            lock.withLock { _ = revokedEnvIDs.insert(environmentID) }
        }
        return tombstone
    }

    public func reinstateNotesEnvironment(environmentID: String) throws -> GoatRevokedEnvTombstone? {
        let reinstated = try GoatNotesOutboxStore.forClient(self).reinstateEnv(environmentID: environmentID)
        lock.withLock { _ = revokedEnvIDs.remove(environmentID) }
        return reinstated
    }

    public func isNotesEnvironmentRevoked(environmentID: String) throws -> Bool {
        if lock.withLock({ revokedEnvIDs.contains(environmentID) }) {
            return true
        }
        return try GoatNotesOutboxStore.forClient(self).isRevokedEnv(environmentID: environmentID)
    }

    // MARK: - List (`notes.list` -> legacy `~/.goat/notes` fallback)

    public func loadNotesFeed(environmentID: String) async throws -> GoatNoteFeedSnapshot {
        let panel = try resolvePanelTransport(for: environmentID)
        _ = try requireAttachedSocket(for: panel.transportEnvironmentID)

        // 1. Canonical standalone Notes Hub RPC (`notes.list`, Hub-relayed via `machine` for fleet peers).
        do {
            let (raw, _) = try await performNotesHubRPC(
                environmentID: environmentID,
                method: NotesHubRPCMethod.list,
                params: [:]
            )
            if let root = LiveGoatCoreClientProjections.parseJSONObject(raw) {
                let container = (root["result"] as? [String: Any])
                    ?? (root["value"] as? [String: Any])
                    ?? root
                if let errorMsg = Self.parseNotesHubErrorMessage(container, defaultMessage: "Could not load notes.") {
                    throw GoatCoreError.rpcFailure(message: errorMsg)
                }
            }
            let canOperate = frames.botSettings.snapshot(for: panel.transportEnvironmentID).canOperate(connected: true)
            let wireBlocked = hasBotNotesWireCollision(for: NotesHubRPCMethod.write)
            if Self.parseNotesHubListResponse(rawJSON: raw, canOperate: canOperate && !wireBlocked) != nil {
                NotesHubCapabilityRegistry.setHostRPCSupport(.supported, client: self, environmentID: panel.logicalEnvironmentID)
                let accessState = resolvedNotesAccessState(
                    transportEnvID: panel.transportEnvironmentID,
                    logicalEnvID: panel.logicalEnvironmentID
                )
                if let hubFeed = Self.parseNotesHubListResponse(
                    rawJSON: raw,
                    canOperate: canOperate && !wireBlocked,
                    accessState: accessState
                ) {
                    return hubFeed
                }
            }
        } catch {
            guard Self.isUnsupportedNotesRPCError(error) else {
                throw Self.unwrapNotesRPCError(error)
            }
        }

        // 2. Legacy host fallback: read-only `~/.goat/notes` 1-level directory listing.
        // Cache ONLY host RPC unsupported status; derive accessState dynamically from live `phone_hello` scopes.
        NotesHubCapabilityRegistry.setHostRPCSupport(.unsupported, client: self, environmentID: panel.logicalEnvironmentID)
        let canOperate = frames.botSettings.snapshot(for: panel.transportEnvironmentID).canOperate(connected: true)
        let fallbackAccess = resolvedNotesAccessState(
            transportEnvID: panel.transportEnvironmentID,
            logicalEnvID: panel.logicalEnvironmentID
        )
        return try await loadLegacyWorkspaceNotesFeed(panel: panel, canOperate: canOperate, accessState: fallbackAccess)
    }

    private func loadLegacyWorkspaceNotesFeed(
        panel: PanelTransportContext,
        canOperate: Bool,
        accessState: NotesHubAccessState
    ) async throws -> GoatNoteFeedSnapshot {
        let rootListing = try await listNotesDirectory(panel: panel, directoryPath: "")
        var rows: [NotesListRow] = []
        var seenPaths = Set<String>()
        var subfolders: [String] = []
        var seenFolders = Set<String>()
        var truncated = rootListing.truncated

        for item in rootListing.entries {
            let rawPath = Self.rawNoteEntryPath(item)
            guard !rawPath.isEmpty else { continue }
            let kind = ((item["kind"] as? String) ?? "").lowercased()
            if kind == "directory" || kind == "dir" {
                let folderName = rawPath.trimmingCharacters(in: CharacterSet(charactersIn: "/"))
                if NotesPathValidator.isValidFolder(folderName), seenFolders.insert(folderName).inserted {
                    subfolders.append(folderName)
                }
                continue
            }
            if let row = Self.makeNoteListRow(from: item, rawPath: rawPath, folderPrefix: nil),
               seenPaths.insert(row.path).inserted {
                rows.append(row)
            }
        }

        if subfolders.count > Self.maxNoteSubfolders {
            truncated = true
        }
        for folder in subfolders.prefix(Self.maxNoteSubfolders) {
            do {
                let subListing = try await listNotesDirectory(panel: panel, directoryPath: folder)
                if subListing.truncated { truncated = true }
                for item in subListing.entries {
                    let rawPath = Self.rawNoteEntryPath(item)
                    guard !rawPath.isEmpty else { continue }
                    let kind = ((item["kind"] as? String) ?? "").lowercased()
                    if kind == "directory" || kind == "dir" { continue }
                    if let row = Self.makeNoteListRow(from: item, rawPath: rawPath, folderPrefix: folder),
                       seenPaths.insert(row.path).inserted {
                        rows.append(row)
                    }
                }
            } catch {
                truncated = true
            }
        }

        return GoatNoteFeedSnapshot(
            notes: rows,
            truncated: truncated,
            canEdit: false,
            canStartWork: canOperate,
            accessState: accessState
        )
    }

    private func listNotesDirectory(
        panel: PanelTransportContext,
        directoryPath: String
    ) async throws -> (entries: [[String: Any]], truncated: Bool) {
        var payload: [String: Any] = [
            "cwd": Self.notesRootCwd,
            "directoryPath": directoryPath,
        ]
        if let remoteMachine = panel.remoteMachine {
            payload["machine"] = remoteMachine.wireObject
        }
        let raw = try await performCanonicalRPC(
            environmentID: panel.transportEnvironmentID,
            method: "workspace_list_entries",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let listing = (root["workspaceListing"] as? [String: Any]) ?? root
        let entries = (listing["notes"] as? [[String: Any]])
            ?? (listing["entries"] as? [[String: Any]])
            ?? []
        let truncated = (listing["truncated"] as? Bool) ?? false
        return (entries, truncated)
    }

    // MARK: - Read (`notes.read` -> legacy `workspace_read_file` fallback)

    public func readNote(environmentID: String, path: String) async throws -> GoatNoteDocument {
        let panel = try resolvePanelTransport(for: environmentID)
        _ = try requireAttachedSocket(for: panel.transportEnvironmentID)

        do {
            let (raw, _) = try await performNotesHubRPC(
                environmentID: environmentID,
                method: NotesHubRPCMethod.read,
                params: ["path": path]
            )
            if let root = LiveGoatCoreClientProjections.parseJSONObject(raw) {
                let container = (root["result"] as? [String: Any])
                    ?? (root["value"] as? [String: Any])
                    ?? root
                if let errorMsg = Self.parseNotesHubErrorMessage(container, defaultMessage: "Could not read note.") {
                    throw GoatCoreError.rpcFailure(message: errorMsg)
                }
            }
            if let doc = Self.parseNotesHubDocumentIfPresent(
                environmentID: panel.logicalEnvironmentID,
                fallbackPath: path,
                rawJSON: raw
            ) {
                if NotesHubCapabilityRegistry.hostRPCSupport(client: self, environmentID: panel.logicalEnvironmentID) == nil {
                    NotesHubCapabilityRegistry.setHostRPCSupport(.supported, client: self, environmentID: panel.logicalEnvironmentID)
                }
                return doc
            }
        } catch {
            guard Self.isUnsupportedNotesRPCError(error) else {
                throw Self.unwrapNotesRPCError(error)
            }
        }

        // P2-2: Legacy fallback confirms this hub does not expose standalone writable Notes RPCs.
        NotesHubCapabilityRegistry.setHostRPCSupport(.unsupported, client: self, environmentID: panel.logicalEnvironmentID)
        var payload: [String: Any] = [
            "cwd": Self.notesRootCwd,
            "relativePath": path,
        ]
        if let remoteMachine = panel.remoteMachine {
            payload["machine"] = remoteMachine.wireObject
        }
        let raw = try await performCanonicalRPC(
            environmentID: panel.transportEnvironmentID,
            method: "workspace_read_file",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        return Self.parseNoteDocument(environmentID: panel.logicalEnvironmentID, path: path, rawJSON: raw)
    }

    // MARK: - Write (`notes.write` — real hub CRUD with optimistic revision conflict handling)

    public func writeNote(
        environmentID: String,
        path: String,
        body: String,
        status: GoatNoteStatus,
        baseRevision: String?
    ) async throws -> GoatNoteWriteOutcome {
        let panel = try resolvePanelTransport(for: environmentID)
        let logicalEnvID = panel.logicalEnvironmentID

        let trimmedBase = baseRevision?.trimmingCharacters(in: .whitespacesAndNewlines)
        let payload: [String: Any] = [
            "path": path,
            "body": body,
            "status": status.rawValue,
            "baseRevision": (trimmedBase?.isEmpty == false ? trimmedBase! : NSNull()),
        ]

        do {
            let (raw, _) = try await performNotesHubRPC(
                environmentID: environmentID,
                method: NotesHubRPCMethod.write,
                params: payload
            )
            let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
            let container = (root["result"] as? [String: Any])
                ?? (root["value"] as? [String: Any])
                ?? root

            if Self.isNoteConflictPayload(container) {
                if let currentObj = container["current"] as? [String: Any],
                   let currentDoc = Self.parseNotesHubDocumentObject(
                       environmentID: logicalEnvID,
                       fallbackPath: path,
                       obj: currentObj
                   ) {
                    return .conflict(current: currentDoc)
                }
                let latest = try await readNote(environmentID: environmentID, path: path)
                return .conflict(current: latest)
            }

            if (container["_tag"] as? String) == "NoteError" {
                let reason = (container["reason"] as? String)?.lowercased() ?? ""
                let msg = (container["message"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
                if reason == "exists", let latest = try? await readNote(environmentID: environmentID, path: path) {
                    return .conflict(current: latest)
                }
                throw GoatCoreError.rpcFailure(
                    message: (msg?.isEmpty == false ? msg! : "Could not save note (\(reason.isEmpty ? "error" : reason)).")
                )
            }

            if let savedDoc = Self.parseNotesHubDocumentIfPresent(
                environmentID: logicalEnvID,
                fallbackPath: path,
                rawJSON: raw,
                fallbackBody: body,
                fallbackStatus: status
            ) {
                NotesHubCapabilityRegistry.setHostRPCSupport(.supported, client: self, environmentID: logicalEnvID)
                return .saved(savedDoc)
            }

            NotesHubCapabilityRegistry.setHostRPCSupport(.unsupported, client: self, environmentID: logicalEnvID)
            throw GoatCoreError.rpcFailure(message: "Editing standalone notes is not supported by this host yet.")
        } catch {
            if Self.isNoteConflictError(error) {
                if let latest = try? await readNote(environmentID: environmentID, path: path) {
                    return .conflict(current: latest)
                }
            }
            if Self.isUnsupportedNotesRPCError(error) {
                NotesHubCapabilityRegistry.setHostRPCSupport(.unsupported, client: self, environmentID: logicalEnvID)
                throw GoatCoreError.rpcFailure(message: "Editing standalone notes is not supported by this host yet.")
            }
            throw Self.unwrapNotesRPCError(error)
        }
    }

    // MARK: - Update (`notes.update` — pin/unpin metadata)

    public func updateNote(
        environmentID: String,
        path: String,
        pinned: Bool?
    ) async throws -> GoatNoteDocument {
        let panel = try resolvePanelTransport(for: environmentID)
        let logicalEnvID = panel.logicalEnvironmentID
        var payload: [String: Any] = ["path": path]
        if let pinned { payload["pinned"] = pinned }
        do {
            let (raw, _) = try await performNotesHubRPC(
                environmentID: environmentID,
                method: NotesHubRPCMethod.update,
                params: payload
            )
            if let root = LiveGoatCoreClientProjections.parseJSONObject(raw) {
                let container = (root["result"] as? [String: Any])
                    ?? (root["value"] as? [String: Any])
                    ?? root
                if let errorMsg = Self.parseNotesHubErrorMessage(container, defaultMessage: "Could not update note.") {
                    throw GoatCoreError.rpcFailure(message: errorMsg)
                }
            }
            if let doc = Self.parseNotesHubDocumentIfPresent(
                environmentID: logicalEnvID,
                fallbackPath: path,
                rawJSON: raw
            ) {
                NotesHubCapabilityRegistry.setHostRPCSupport(.supported, client: self, environmentID: logicalEnvID)
                return doc
            }
            throw GoatCoreError.rpcFailure(message: "Updating note metadata is not supported by this host yet.")
        } catch {
            if Self.isUnsupportedNotesRPCError(error) {
                throw GoatCoreError.rpcFailure(message: "Updating note metadata is not supported by this host yet.")
            }
            throw Self.unwrapNotesRPCError(error)
        }
    }

    // MARK: - Delete (`notes.delete` — optimistic revision delete)

    public func deleteNote(environmentID: String, path: String, baseRevision: String?) async throws {
        _ = try resolvePanelTransport(for: environmentID)

        var resolvedRevision = baseRevision?.trimmingCharacters(in: .whitespacesAndNewlines)
        if resolvedRevision == nil || resolvedRevision?.isEmpty == true {
            resolvedRevision = try? await readNote(environmentID: environmentID, path: path).revision?.trimmingCharacters(in: .whitespacesAndNewlines)
        }
        // P1-4 (`packages/contracts/src/notes.ts:151-155`): `NotesDeleteInput` requires non-empty `baseRevision`.
        guard let rev = resolvedRevision, !rev.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Reload this note before deleting (missing revision).")
        }

        let payload: [String: Any] = [
            "path": path,
            "baseRevision": rev,
        ]

        do {
            let (raw, _) = try await performNotesHubRPC(
                environmentID: environmentID,
                method: NotesHubRPCMethod.delete,
                params: payload
            )
            let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
            let container = (root["result"] as? [String: Any])
                ?? (root["value"] as? [String: Any])
                ?? root

            if Self.isNoteConflictPayload(container) {
                let msg = (container["message"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
                throw GoatCoreError.rpcFailure(
                    message: (msg?.isEmpty == false ? msg! : "This note changed on the hub. Reload before deleting.")
                )
            }
            if (container["_tag"] as? String) == "NoteError" {
                let msg = (container["message"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
                throw GoatCoreError.rpcFailure(message: (msg?.isEmpty == false ? msg! : "Could not delete note."))
            }
            let hasDeleteAck = (container["path"] as? String)?.isEmpty == false
                || (container["deleted"] as? Bool) == true
                || (container["ok"] as? Bool) == true
            if hasDeleteAck {
                return
            }
            throw GoatCoreError.rpcFailure(message: "Deleting notes is not supported by this host yet.")
        } catch {
            if Self.isUnsupportedNotesRPCError(error) {
                throw GoatCoreError.rpcFailure(message: "Deleting notes is not supported by this host yet.")
            }
            throw Self.unwrapNotesRPCError(error)
        }
    }

    // MARK: - Work Targets & Start Work (`notes.workTargets` / `notes.startWork` -> catalog fallback)

    public func loadNoteWorkTargets(environmentID: String) async throws -> GoatNoteWorkTargetsSnapshot {
        let panel = try resolvePanelTransport(for: environmentID)
        let envID = panel.logicalEnvironmentID
        let hubLabel = machineDisplayName(for: envID)
        let allModels = frames.catalog.liveModelsByEnvironment()

        if let (raw, _) = try? await performNotesHubRPC(
            environmentID: environmentID,
            method: NotesHubRPCMethod.workTargets,
            params: [:]
        ), var parsed = Self.parseNotesWorkTargets(
            rawJSON: raw,
            hubEnvID: envID,
            hubLabel: hubLabel,
            allModels: allModels
        ) {
            // P1-4: Populate remote host projects via `notes.workTargetProjects`, falling back to catalog.
            var projectsByHost = parsed.projectsByHost
            for host in parsed.hosts where !host.isHub {
                if let (remoteRaw, _) = try? await performNotesHubRPC(
                    environmentID: environmentID,
                    method: NotesHubRPCMethod.workTargetProjects,
                    params: ["host": host.id]
                ), let remoteProjects = Self.parseNotesWorkTargetProjects(rawJSON: remoteRaw, hostID: host.id) {
                    projectsByHost[host.id] = remoteProjects
                } else {
                    projectsByHost[host.id] = frames.catalog.liveProjects(environmentID: host.id)
                        .filter { !$0.isArchived }
                        .map {
                            GoatNoteWorkProject(
                                id: $0.id,
                                environmentID: $0.environmentID,
                                title: $0.title,
                                workspaceRoot: $0.workspaceRoot
                            )
                        }
                }
            }
            parsed = GoatNoteWorkTargetsSnapshot(
                hosts: parsed.hosts,
                projectsByHost: projectsByHost,
                modelsByHost: parsed.modelsByHost
            )
            return parsed
        }

        var hosts: [GoatNoteWorkHost] = [
            GoatNoteWorkHost(id: envID, label: NotesL10n.thisHubLabel(hubLabel), isHub: true),
        ]
        let connected = lock.withLock { Set(socketIDByEnv.keys) }
        for peer in frames.catalog.liveFleetPeers(connectedTransports: connected)
            where !peer.isHidden && peer.isEnabled && peer.nodeID != envID {
            hosts.append(GoatNoteWorkHost(id: peer.nodeID, label: peer.label, isHub: false))
        }
        var projectsByHost: [String: [GoatNoteWorkProject]] = [:]
        for host in hosts {
            let list = frames.catalog.liveProjects(environmentID: host.id)
                .filter { !$0.isArchived }
                .map {
                    GoatNoteWorkProject(
                        id: $0.id,
                        environmentID: $0.environmentID,
                        title: $0.title,
                        workspaceRoot: $0.workspaceRoot
                    )
                }
            projectsByHost[host.id] = list
        }
        var modelsByHost: [String: [GoatNoteWorkModelOption]] = [:]
        for host in hosts {
            // Strict per-host isolation: never fall back to another host's model catalog.
            let catalog = allModels[host.id]
            modelsByHost[host.id] = (catalog?.models ?? []).map {
                GoatNoteWorkModelOption(id: $0.id, label: $0.displayName, providerLabel: $0.providerLabel)
            }
        }
        return GoatNoteWorkTargetsSnapshot(
            hosts: hosts,
            projectsByHost: projectsByHost,
            modelsByHost: modelsByHost
        )
    }

    public func startWorkFromNote(
        environmentID: String,
        path: String,
        targetEnvironmentID: String,
        projectID: String,
        modelID: String?,
        clientRequestID: String
    ) async throws -> GoatThreadRef {
        let panel = try resolvePanelTransport(for: environmentID)
        let hubEnvID = panel.logicalEnvironmentID
        let targetEnvID = targetEnvironmentID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            ? hubEnvID : targetEnvironmentID
        let project = frames.catalog.liveProjects(environmentID: targetEnvID).first(where: { $0.id == projectID })

        // 1. Canonical `notes.startWork` hub RPC when supported.
        let targetWire: [String: Any] = if targetEnvID == hubEnvID {
            ["type": "hub", "projectId": projectID]
        } else {
            ["type": "host", "host": targetEnvID, "projectPath": project?.workspaceRoot ?? projectID]
        }
        var startWorkParams: [String: Any] = [
            "path": path,
            "requestId": clientRequestID,
            "target": targetWire,
        ]
        if let modelID, !modelID.isEmpty, modelID != "default" {
            let instanceID = frames.catalog.providerInstanceID(forModelID: modelID, environmentID: targetEnvID) ?? "default"
            startWorkParams["modelSelection"] = [
                "instanceId": instanceID,
                "model": modelID,
            ]
        }
        do {
            let (raw, _) = try await performNotesHubRPC(
                environmentID: environmentID,
                method: NotesHubRPCMethod.startWork,
                params: startWorkParams,
                clientRequestID: clientRequestID
            )
            let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
            let container = (root["result"] as? [String: Any])
                ?? (root["value"] as? [String: Any])
                ?? root
            // P1-4: Surface JSON `NoteError` (especially `launch_ambiguous` / `launch_failed`) immediately;
            // NEVER fall through to legacy `start_thread` which could create duplicate threads.
            if (container["_tag"] as? String) == "NoteError" || (container["error"] as? String) == "NoteError" {
                let reason = (container["reason"] as? String)?.lowercased() ?? ""
                let msg = (container["message"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
                let fallback = reason == "launch_ambiguous"
                    ? "Could not confirm whether remote work started. Check the host's threads before retrying."
                    : "Could not start work from this note."
                throw GoatCoreError.rpcFailure(message: (msg?.isEmpty == false ? msg! : fallback))
            }
            if let threadID = (container["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
               !threadID.isEmpty {
                notifyWorkspaceChanged()
                let resolvedTarget = (container["host"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
                let finalEnv = (resolvedTarget?.isEmpty == false ? resolvedTarget! : targetEnvID)
                return GoatThreadRef(environmentId: finalEnv, threadId: threadID)
            }
            // Only fall back to legacy `start_thread` when the host returned an empty `{}` stub.
            if !container.isEmpty {
                throw GoatCoreError.rpcFailure(message: "Host did not return a created thread ID for note launch.")
            }
        } catch {
            guard Self.isUnsupportedNotesRPCError(error) else {
                throw Self.unwrapNotesRPCError(error)
            }
        }

        // 2. Legacy host fallback: read note body (or local outbox draft) + `start_thread`.
        let noteBody: String
        do {
            noteBody = try await readNote(environmentID: hubEnvID, path: path).body
        } catch let readError {
            if let draft = GoatNotesOutboxStore.forClient(self).entry(environmentID: hubEnvID, path: path) {
                noteBody = draft.body
            } else {
                throw readError
            }
        }
        let prompt = noteBody.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            ? "Work on note `\(path)`."
            : "Start work from note `\(path)`:\n\n\(noteBody)"

        let (transportEnvID, remoteMachine) = try resolveNewTaskTransport(for: targetEnvID)
        var params: [String: Any] = [
            "kind": "user",
            "runtimeMode": ComposerRuntimeMode.fullAccess.rawValue,
            "interactionMode": ComposerInteractionMode.build.rawValue,
            "text": prompt,
            "title": GoatNoteDocument.defaultTitle(forPath: path),
        ]
        if let remoteMachine {
            params["machine"] = remoteMachine.wireObject
        }
        if !projectID.isEmpty {
            params["projectId"] = projectID
        }
        if let root = project?.workspaceRoot, !root.isEmpty {
            params["cwd"] = root
        }
        if let modelID, !modelID.isEmpty, modelID != "default" {
            let instanceID = frames.catalog.providerInstanceID(forModelID: modelID, environmentID: targetEnvID) ?? "default"
            params["modelSelection"] = [
                "instanceId": instanceID,
                "model": modelID,
            ]
        }
        let raw = try await performCanonicalRPC(
            environmentID: transportEnvID,
            method: "start_thread",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: clientRequestID
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        guard let rawThreadID = ((root["threadId"] as? String)
            ?? ((root["thread"] as? [String: Any])?["id"] as? String)
            ?? (root["id"] as? String))?.trimmingCharacters(in: .whitespacesAndNewlines),
              !rawThreadID.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Host did not return a created thread ID.")
        }
        notifyWorkspaceChanged()
        return GoatThreadRef(environmentId: targetEnvID, threadId: rawThreadID)
    }
}
