import Foundation

// MARK: - LiveGoatCoreClient Notes Relay

extension LiveGoatCoreClient {
    private static let notesRootCwd = "~/.goat/notes"
    private static let maxNoteSubfolders = 32

    /// The Rust host does not yet expose a standalone notes write `ClientFrame` (`workspace_write_file`
    /// resolves `threadId` to a thread's git worktree, never `~/.goat/notes`). Keep live hosts strictly
    /// read-only until a dedicated notes-write frame ships.
    public var canEditNotes: Bool { false }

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

    public func loadNotesFeed(environmentID: String) async throws -> GoatNoteFeedSnapshot {
        // Standalone `~/.goat/notes` reads are paired-hub only: `remote_panel` requires `threadId`
        // and confines peer `workspace_list_entries` to a thread's workspace (`unary.rs:33-46`).
        let envID = try resolveEnvironmentID(explicit: environmentID)
        _ = try requireAttachedSocket(for: envID)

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
                // Keep successfully listed folders visible while flagging partial listing.
                truncated = true
            }
        }

        let botSnap = frames.botSettings.snapshot(for: envID)
        let canOperate = botSnap.canOperate(connected: true)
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

    private static func rawNoteEntryPath(_ item: [String: Any]) -> String {
        ((item["path"] as? String) ?? (item["relativePath"] as? String) ?? (item["name"] as? String) ?? "")
            .trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private static func makeNoteListRow(
        from item: [String: Any],
        rawPath: String,
        folderPrefix: String?
    ) -> NotesListRow? {
        let normalizedPath: String = {
            if let folderPrefix, !folderPrefix.isEmpty, !rawPath.contains("/") {
                return "\(folderPrefix)/\(rawPath)"
            }
            return rawPath
        }()
        guard normalizedPath.hasSuffix(".md") else { return nil }
        let parts = normalizedPath.split(separator: "/").map(String.init)
        guard parts.count == 1 || parts.count == 2 else { return nil }
        let fileName = parts.last ?? normalizedPath
        let stem = fileName.hasSuffix(".md") ? String(fileName.dropLast(3)) : fileName
        guard !stem.isEmpty, !fileName.hasPrefix(".") else { return nil }
        let title = (item["title"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? stem
        let folder = parts.count > 1 ? parts.dropLast().joined(separator: "/") : nil
        let status = GoatNoteStatus(wire: item["status"] as? String).label
        let preview = (item["preview"] as? String).flatMap { $0.isEmpty ? nil : $0 }
        let pinned = (item["pinned"] as? Bool) ?? false
        return NotesListRow(
            path: normalizedPath,
            title: title,
            preview: preview,
            folder: folder,
            status: status,
            pinned: pinned,
            sync: .synced
        )
    }

    public func readNote(environmentID: String, path: String) async throws -> GoatNoteDocument {
        let envID = try resolveEnvironmentID(explicit: environmentID)
        _ = try requireAttachedSocket(for: envID)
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

    public func writeNote(
        environmentID: String,
        path: String,
        body: String,
        status: GoatNoteStatus,
        baseRevision: String?
    ) async throws -> GoatNoteWriteOutcome {
        _ = (environmentID, path, body, status, baseRevision)
        // `ClientFrame::WorkspaceWriteFile` ignores `cwd` and writes into `threadId`'s git workspace;
        // never hijack a thread workspace for standalone notes. Fail closed honestly until the host
        // exposes a dedicated notes-write RPC.
        throw GoatCoreError.rpcFailure(message: "Editing standalone notes is not supported by this host yet.")
    }

    public func deleteNote(environmentID: String, path: String, baseRevision: String?) async throws {
        _ = (environmentID, path, baseRevision)
        throw GoatCoreError.rpcFailure(message: "Deleting notes is not supported by this host yet.")
    }

    public func loadNoteWorkTargets(environmentID: String) async throws -> GoatNoteWorkTargetsSnapshot {
        let envID = try resolveEnvironmentID(explicit: environmentID)
        let hubLabel = machineDisplayName(for: envID)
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
        let allModels = frames.catalog.liveModelsByEnvironment()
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

        let project = frames.catalog.liveProjects(environmentID: targetEnvID).first(where: { $0.id == projectID })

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

    private static func parseNoteDocument(
        environmentID: String,
        path: String,
        rawJSON: String?
    ) -> GoatNoteDocument {
        let root = LiveGoatCoreClientProjections.parseJSONObject(rawJSON) ?? [:]
        let fileObj = (root["workspaceFile"] as? [String: Any])
            ?? (root["note"] as? [String: Any])
            ?? root
        let body = (fileObj["contents"] as? String)
            ?? (fileObj["content"] as? String)
            ?? (fileObj["body"] as? String)
            ?? ""
        let title = (fileObj["title"] as? String).flatMap { $0.isEmpty ? nil : $0 }
            ?? GoatNoteDocument.defaultTitle(forPath: path)
        let status = GoatNoteStatus(wire: fileObj["status"] as? String)
        let pinned = (fileObj["pinned"] as? Bool) ?? false
        let revision = (fileObj["version"] as? String)
            ?? (fileObj["revision"] as? String)
        let updatedAt = fileObj["updatedAt"] as? String
        return GoatNoteDocument(
            environmentID: environmentID,
            path: path,
            title: title,
            body: body,
            status: status,
            pinned: pinned,
            revision: revision,
            updatedAt: updatedAt
        )
    }
}
