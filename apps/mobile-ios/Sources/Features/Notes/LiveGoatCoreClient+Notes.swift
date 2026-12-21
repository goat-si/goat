import Foundation

// MARK: - LiveGoatCoreClient Notes Hub Relay

extension LiveGoatCoreClient {
    private static let notesRootCwd = "~/.goat/notes"
    private static let maxNoteSubfolders = 32

    /// Canonical unmangled `snake_case` standalone Notes hub RPC method names (`P0-1`).
    /// Never uses dot-case `"notes.list"` / `"notes.write"` / `"notes.update"`, which
    /// `crates/goat2-client-core/src/pipeline/wire_map.rs` aliases onto Bot Notes (`list_bot_notes` / `write_bot_notes`).
    enum NotesHubRPCMethod {
        static let list = "notes_list"
        static let read = "notes_read"
        static let write = "notes_write"
        static let update = "notes_update"
        static let delete = "notes_delete"
        static let workTargets = "notes_work_targets"
        static let workTargetProjects = "notes_work_target_projects"
        static let startWork = "notes_start_work"
    }

    /// True once a connected hub has confirmed live standalone Notes hub RPC writability.
    public var canEditNotes: Bool {
        NotesHubCapabilityRegistry.anyWritable(client: self)
    }

    /// Strict per-environment writability check (`P0-2`): Hub A confirming writable Notes
    /// never leaks edit/delete controls onto a read-only or legacy Hub B.
    public func canEditNotes(environmentID: String) -> Bool {
        let trimmed = environmentID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return false }
        let resolved = (try? resolveEnvironmentID(explicit: trimmed)) ?? trimmed
        return NotesHubCapabilityRegistry.isWritable(client: self, environmentID: resolved) == true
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

    // MARK: - List (`notes_list` -> legacy `~/.goat/notes` fallback)

    public func loadNotesFeed(environmentID: String) async throws -> GoatNoteFeedSnapshot {
        let envID = try resolveEnvironmentID(explicit: environmentID)
        _ = try requireAttachedSocket(for: envID)
        let botSnap = frames.botSettings.snapshot(for: envID)
        let canOperate = botSnap.canOperate(connected: true)

        // 1. Canonical standalone Notes Hub RPC (`notes_list`, unmangled by `wire_map.rs`).
        do {
            let raw = try await performCanonicalRPCWithStructuredError(
                environmentID: envID,
                method: NotesHubRPCMethod.list,
                paramsJSON: "{}",
                clientRequestID: UUID().uuidString
            )
            if let hubFeed = Self.parseNotesHubListResponse(rawJSON: raw, canOperate: canOperate) {
                NotesHubCapabilityRegistry.setWritable(canOperate, client: self, environmentID: envID)
                return hubFeed
            }
        } catch {
            guard Self.isUnsupportedNotesRPCError(error) else {
                throw Self.unwrapNotesRPCError(error)
            }
        }

        // 2. Legacy host fallback: read-only `~/.goat/notes` 1-level directory listing.
        NotesHubCapabilityRegistry.setWritable(false, client: self, environmentID: envID)
        return try await loadLegacyWorkspaceNotesFeed(environmentID: envID, canOperate: canOperate)
    }

    private func loadLegacyWorkspaceNotesFeed(
        environmentID envID: String,
        canOperate: Bool
    ) async throws -> GoatNoteFeedSnapshot {
        let rootListing = try await listNotesDirectory(environmentID: envID, directoryPath: "")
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
                let subListing = try await listNotesDirectory(environmentID: envID, directoryPath: folder)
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
            canStartWork: canOperate
        )
    }

    private func listNotesDirectory(
        environmentID: String,
        directoryPath: String
    ) async throws -> (entries: [[String: Any]], truncated: Bool) {
        let payload: [String: Any] = [
            "cwd": Self.notesRootCwd,
            "directoryPath": directoryPath,
        ]
        let raw = try await performCanonicalRPC(
            environmentID: environmentID,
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

    // MARK: - Read (`notes_read` -> legacy `workspace_read_file` fallback)

    public func readNote(environmentID: String, path: String) async throws -> GoatNoteDocument {
        let envID = try resolveEnvironmentID(explicit: environmentID)
        _ = try requireAttachedSocket(for: envID)

        do {
            let raw = try await performCanonicalRPCWithStructuredError(
                environmentID: envID,
                method: NotesHubRPCMethod.read,
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["path": path]),
                clientRequestID: UUID().uuidString
            )
            if let doc = Self.parseNotesHubDocumentIfPresent(environmentID: envID, fallbackPath: path, rawJSON: raw) {
                if NotesHubCapabilityRegistry.isWritable(client: self, environmentID: envID) == nil {
                    let canOperate = frames.botSettings.snapshot(for: envID).canOperate(connected: true)
                    NotesHubCapabilityRegistry.setWritable(canOperate, client: self, environmentID: envID)
                }
                return doc
            }
        } catch {
            guard Self.isUnsupportedNotesRPCError(error) else {
                throw Self.unwrapNotesRPCError(error)
            }
        }

        // P2-2: Legacy fallback confirms this hub does not expose standalone writable Notes RPCs.
        NotesHubCapabilityRegistry.setWritable(false, client: self, environmentID: envID)
        let payload: [String: Any] = [
            "cwd": Self.notesRootCwd,
            "relativePath": path,
        ]
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "workspace_read_file",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        return Self.parseNoteDocument(environmentID: envID, path: path, rawJSON: raw)
    }

    // MARK: - Write (`notes_write` — real hub CRUD with optimistic revision conflict handling)

    public func writeNote(
        environmentID: String,
        path: String,
        body: String,
        status: GoatNoteStatus,
        baseRevision: String?
    ) async throws -> GoatNoteWriteOutcome {
        let envID = try resolveEnvironmentID(explicit: environmentID)
        _ = try requireAttachedSocket(for: envID)

        let trimmedBase = baseRevision?.trimmingCharacters(in: .whitespacesAndNewlines)
        let payload: [String: Any] = [
            "path": path,
            "body": body,
            "status": status.rawValue,
            "baseRevision": (trimmedBase?.isEmpty == false ? trimmedBase! : NSNull()),
        ]

        do {
            let raw = try await performCanonicalRPCWithStructuredError(
                environmentID: envID,
                method: NotesHubRPCMethod.write,
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
                clientRequestID: UUID().uuidString
            )
            let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
            let container = (root["result"] as? [String: Any]) ?? root

            if Self.isNoteConflictPayload(container) {
                if let currentObj = container["current"] as? [String: Any],
                   let currentDoc = Self.parseNotesHubDocumentObject(
                       environmentID: envID,
                       fallbackPath: path,
                       obj: currentObj
                   ) {
                    return .conflict(current: currentDoc)
                }
                let latest = try await readNote(environmentID: envID, path: path)
                return .conflict(current: latest)
            }

            if (container["_tag"] as? String) == "NoteError" {
                let reason = (container["reason"] as? String)?.lowercased() ?? ""
                let msg = (container["message"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
                if reason == "exists", let latest = try? await readNote(environmentID: envID, path: path) {
                    return .conflict(current: latest)
                }
                throw GoatCoreError.rpcFailure(
                    message: (msg?.isEmpty == false ? msg! : "Could not save note (\(reason.isEmpty ? "error" : reason)).")
                )
            }

            if let savedDoc = Self.parseNotesHubDocumentIfPresent(
                environmentID: envID,
                fallbackPath: path,
                rawJSON: raw,
                fallbackBody: body,
                fallbackStatus: status
            ) {
                NotesHubCapabilityRegistry.setWritable(true, client: self, environmentID: envID)
                return .saved(savedDoc)
            }

            NotesHubCapabilityRegistry.setWritable(false, client: self, environmentID: envID)
            throw GoatCoreError.rpcFailure(message: "Editing standalone notes is not supported by this host yet.")
        } catch {
            if Self.isNoteConflictError(error) {
                if let latest = try? await readNote(environmentID: envID, path: path) {
                    return .conflict(current: latest)
                }
            }
            if Self.isUnsupportedNotesRPCError(error) {
                NotesHubCapabilityRegistry.setWritable(false, client: self, environmentID: envID)
                throw GoatCoreError.rpcFailure(message: "Editing standalone notes is not supported by this host yet.")
            }
            throw Self.unwrapNotesRPCError(error)
        }
    }

    // MARK: - Update (`notes_update` — pin/unpin metadata)

    public func updateNote(
        environmentID: String,
        path: String,
        pinned: Bool?
    ) async throws -> GoatNoteDocument {
        let envID = try resolveEnvironmentID(explicit: environmentID)
        _ = try requireAttachedSocket(for: envID)
        var payload: [String: Any] = ["path": path]
        if let pinned { payload["pinned"] = pinned }
        do {
            let raw = try await performCanonicalRPCWithStructuredError(
                environmentID: envID,
                method: NotesHubRPCMethod.update,
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
                clientRequestID: UUID().uuidString
            )
            if let doc = Self.parseNotesHubDocumentIfPresent(environmentID: envID, fallbackPath: path, rawJSON: raw) {
                NotesHubCapabilityRegistry.setWritable(true, client: self, environmentID: envID)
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

    // MARK: - Delete (`notes_delete` — optimistic revision delete)

    public func deleteNote(environmentID: String, path: String, baseRevision: String?) async throws {
        let envID = try resolveEnvironmentID(explicit: environmentID)
        _ = try requireAttachedSocket(for: envID)

        var resolvedRevision = baseRevision?.trimmingCharacters(in: .whitespacesAndNewlines)
        if resolvedRevision == nil || resolvedRevision?.isEmpty == true {
            resolvedRevision = try? await readNote(environmentID: envID, path: path).revision?.trimmingCharacters(in: .whitespacesAndNewlines)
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
            let raw = try await performCanonicalRPCWithStructuredError(
                environmentID: envID,
                method: NotesHubRPCMethod.delete,
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
                clientRequestID: UUID().uuidString
            )
            let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
            let container = (root["result"] as? [String: Any]) ?? root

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

    // MARK: - Work Targets & Start Work (`notes_work_targets` / `notes_start_work` -> catalog fallback)

    public func loadNoteWorkTargets(environmentID: String) async throws -> GoatNoteWorkTargetsSnapshot {
        let envID = try resolveEnvironmentID(explicit: environmentID)
        let hubLabel = machineDisplayName(for: envID)
        let allModels = frames.catalog.liveModelsByEnvironment()

        if let raw = try? await performCanonicalRPCWithStructuredError(
            environmentID: envID,
            method: NotesHubRPCMethod.workTargets,
            paramsJSON: "{}",
            clientRequestID: UUID().uuidString
        ), var parsed = Self.parseNotesWorkTargets(
            rawJSON: raw,
            hubEnvID: envID,
            hubLabel: hubLabel,
            allModels: allModels
        ) {
            // P1-4: Populate remote host projects via `notes_work_target_projects`, falling back to catalog.
            var projectsByHost = parsed.projectsByHost
            for host in parsed.hosts where !host.isHub {
                if let remoteRaw = try? await performCanonicalRPCWithStructuredError(
                    environmentID: envID,
                    method: NotesHubRPCMethod.workTargetProjects,
                    paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["host": host.id]),
                    clientRequestID: UUID().uuidString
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
            GoatNoteWorkHost(id: envID, label: "This hub (\(hubLabel))", isHub: true),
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
        let hubEnvID = try resolveEnvironmentID(explicit: environmentID)
        let targetEnvID = targetEnvironmentID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            ? hubEnvID : targetEnvironmentID
        let project = frames.catalog.liveProjects(environmentID: targetEnvID).first(where: { $0.id == projectID })

        // 1. Canonical `notes_start_work` hub RPC when supported.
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
            let raw = try await performCanonicalRPCWithStructuredError(
                environmentID: hubEnvID,
                method: NotesHubRPCMethod.startWork,
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(startWorkParams),
                clientRequestID: clientRequestID
            )
            let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
            let container = (root["result"] as? [String: Any]) ?? root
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
