import Foundation

// MARK: - LiveGoatCoreClient Notes Hub Relay

extension LiveGoatCoreClient {
    private static let notesRootCwd = "~/.goat/notes"
    private static let maxNoteSubfolders = 32

    /// Canonical standalone Notes Hub RPC method names (`packages/contracts/src/notesRpc.ts`).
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

    /// Capability a hub lists in \`phone_hello\` once it relays \`notes.*\` to its peers. No GOAT 2 host does yet: a hub refuses a
    /// relayed request that names no thread (\`crates/goat2-host-peer/src/remote_panel.rs:109\`), and notes have none.
    static let remotePeerNotesCapability = "notes.remotePeer"

    private func relaysNotesToPeers(hubEnvironmentID: String) -> Bool {
        frames.livePreview.hasCapability(Self.remotePeerNotesCapability, for: hubEnvironmentID)
    }

    private static func remoteNotesNeedPairing() -> GoatCoreError {
        .rpcFailure(message: GoatL10n.sourceText("Pair this phone with that computer to use its notes."))
    }

    /// Defensive guard ensuring a stale bridge never remaps `notes.*` to Bot Notes aliases.
    func hasBotNotesWireCollision(for method: String) -> Bool {
        let mapped = bridge.canonicalMethodName(method)
        return mapped != method && (mapped == "list_bot_notes" || mapped == "write_bot_notes")
    }

    private func performNotesHubRPC(
        environmentID: String, method: String, params: [String: Any], clientRequestID: String = UUID().uuidString
    ) async throws -> (rawJSON: String?, panel: PanelTransportContext) {
        if hasBotNotesWireCollision(for: method) {
            throw LiveStructuredRPCError(
                reason: "wire_collision",
                message: "Notes hub RPC '\(method)' cannot be remapped to '\(bridge.canonicalMethodName(method))'."
            )
        }
        let panel = try resolvePanelTransport(for: environmentID)
        _ = try requireAttachedSocket(for: panel.transportEnvironmentID)
        guard panel.remoteMachine == nil || relaysNotesToPeers(hubEnvironmentID: panel.transportEnvironmentID) else {
            throw Self.remoteNotesNeedPairing()
        }
        var routedParams = params
        if let remoteMachine = panel.remoteMachine, routedParams["machine"] == nil {
            routedParams["machine"] = remoteMachine.wireObject
        }
        let raw = try await performCanonicalRPCWithStructuredError(
            environmentID: panel.transportEnvironmentID, method: method,
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(routedParams), clientRequestID: clientRequestID
        )
        return (raw, panel)
    }

    private static func unwrapNotesContainer(_ rawJSON: String?) -> [String: Any] {
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(rawJSON) else { return [:] }
        return (root["result"] as? [String: Any]) ?? (root["value"] as? [String: Any]) ?? root
    }

    private static func throwIfNotesHubError(_ rawJSON: String?, defaultMessage: String) throws {
        let container = unwrapNotesContainer(rawJSON)
        if !container.isEmpty, let msg = parseNotesHubErrorMessage(container, defaultMessage: defaultMessage) {
            throw GoatCoreError.rpcFailure(message: msg)
        }
    }

    /// A host answered a Notes call of its own service. The old notes folder a GOAT 2 host can list does not count.
    public var offersNotes: Bool { !NotesHubCapabilityRegistry.supportedEnvironmentIDs(client: self).isEmpty }

    public func offersNotes(environmentID: String) -> Bool {
        let logicalID = (try? resolvePanelTransport(for: environmentID))?.logicalEnvironmentID ?? environmentID
        return NotesHubCapabilityRegistry.hostRPCSupport(client: self, environmentID: logicalID) == .supported
    }

    /// True once a connected hub confirms live standalone Notes RPC writability with operate scope.
    public var canEditNotes: Bool {
        NotesHubCapabilityRegistry.supportedEnvironmentIDs(client: self).contains { notesAccessState(environmentID: $0) == .editable }
    }

    public func canEditNotes(environmentID: String) -> Bool {
        notesAccessState(environmentID: environmentID) == .editable
    }

    public func notesAccessState(environmentID: String) -> NotesHubAccessState {
        let trimmed = environmentID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return .connectionReadOnly }
        let panel = try? resolvePanelTransport(for: trimmed)
        let logicalEnvID = panel?.logicalEnvironmentID ?? (try? resolveEnvironmentID(explicit: trimmed)) ?? trimmed
        return resolvedNotesAccessState(transportEnvID: panel?.transportEnvironmentID ?? logicalEnvID, logicalEnvID: logicalEnvID)
    }

    private func resolvedNotesAccessState(transportEnvID: String, logicalEnvID: String) -> NotesHubAccessState {
        if hasBotNotesWireCollision(for: NotesHubRPCMethod.write) { return .hostUnsupported }
        let botSnap = frames.botSettings.snapshot(for: transportEnvID)
        guard botSnap.phoneHelloReceived else { return .checking }
        if transportEnvID != logicalEnvID, !relaysNotesToPeers(hubEnvironmentID: transportEnvID) { return .hostUnsupported }
        guard botSnap.canOperate(connected: true) else { return .connectionReadOnly }
        switch NotesHubCapabilityRegistry.hostRPCSupport(client: self, environmentID: logicalEnvID) {
        case .supported: return .editable
        case .unsupported: return .hostUnsupported
        case nil: return .checking
        }
    }

    public var notesOutboxBackend: (any GoatNotesOutboxBackend)? { (bridge as? any NativeNotesOutboxBridge)?.notesOutboxBackend }
    public var allowsEphemeralNotesOutboxFallback: Bool { !UniFFINativeClientBridge.isAvailable }

    public func revokeNotesEnvironment(environmentID: String, reason: GoatRevokedEnvReason, nowMs: UInt64? = nil) throws -> GoatRevokedEnvTombstone {
        let tombstone = try GoatNotesOutboxStore.forClient(self).revokeEnv(environmentID: environmentID, reason: reason, nowMs: nowMs)
        if tombstone.active { lock.withLock { _ = revokedEnvIDs.insert(environmentID) } }
        return tombstone
    }

    public func reinstateNotesEnvironment(environmentID: String) throws -> GoatRevokedEnvTombstone? {
        let reinstated = try GoatNotesOutboxStore.forClient(self).reinstateEnv(environmentID: environmentID)
        lock.withLock { _ = revokedEnvIDs.remove(environmentID) }
        return reinstated
    }

    public func isNotesEnvironmentRevoked(environmentID: String) throws -> Bool {
        if lock.withLock({ revokedEnvIDs.contains(environmentID) }) { return true }
        return try GoatNotesOutboxStore.forClient(self).isRevokedEnv(environmentID: environmentID)
    }

    // MARK: - List (`notes.list` -> legacy `~/.goat/notes` `.hostUnsupported` fallback)

    public func loadNotesFeed(environmentID: String) async throws -> GoatNoteFeedSnapshot {
        let panel = try resolvePanelTransport(for: environmentID)
        _ = try requireAttachedSocket(for: panel.transportEnvironmentID)
        do {
            let (raw, _) = try await performNotesHubRPC(environmentID: environmentID, method: NotesHubRPCMethod.list, params: [:])
            try Self.throwIfNotesHubError(raw, defaultMessage: GoatL10n.sourceText("Could not load notes."))
            let canOperate = frames.botSettings.snapshot(for: panel.transportEnvironmentID).canOperate(connected: true)
                && !hasBotNotesWireCollision(for: NotesHubRPCMethod.write)
            let provisionalAccess = resolvedNotesAccessState(transportEnvID: panel.transportEnvironmentID, logicalEnvID: panel.logicalEnvironmentID)
            let nextAccess: NotesHubAccessState = (provisionalAccess == .checking) ? (canOperate ? .editable : .connectionReadOnly) : provisionalAccess
            if let hubFeed = Self.parseNotesHubListResponse(rawJSON: raw, canOperate: canOperate, accessState: nextAccess) {
                NotesHubCapabilityRegistry.setHostRPCSupport(.supported, client: self, environmentID: panel.logicalEnvironmentID)
                let finalAccess = resolvedNotesAccessState(transportEnvID: panel.transportEnvironmentID, logicalEnvID: panel.logicalEnvironmentID)
                return finalAccess == hubFeed.accessState ? hubFeed : GoatNoteFeedSnapshot(
                    notes: hubFeed.notes, truncated: hubFeed.truncated,
                    canEdit: canOperate && finalAccess == .editable, canStartWork: canOperate, accessState: finalAccess
                )
            }
        } catch {
            guard Self.isUnsupportedNotesRPCError(error) else { throw Self.unwrapNotesRPCError(error) }
        }

        NotesHubCapabilityRegistry.setHostRPCSupport(.unsupported, client: self, environmentID: panel.logicalEnvironmentID)
        let canOperate = frames.botSettings.snapshot(for: panel.transportEnvironmentID).canOperate(connected: true)
        let fallbackAccess = resolvedNotesAccessState(transportEnvID: panel.transportEnvironmentID, logicalEnvID: panel.logicalEnvironmentID)
        return try await loadLegacyWorkspaceNotesFeed(panel: panel, canOperate: canOperate, accessState: fallbackAccess)
    }

    private func loadLegacyWorkspaceNotesFeed(panel: PanelTransportContext, canOperate: Bool, accessState: NotesHubAccessState) async throws -> GoatNoteFeedSnapshot {
        let rootListing = try await listNotesDirectory(panel: panel, directoryPath: "")
        var rows: [NotesListRow] = [], seenPaths = Set<String>(), subfolders: [String] = [], seenFolders = Set<String>()
        var truncated = rootListing.truncated
        for item in rootListing.entries {
            let rawPath = Self.rawNoteEntryPath(item)
            guard !rawPath.isEmpty else { continue }
            let kind = ((item["kind"] as? String) ?? "").lowercased()
            if kind == "directory" || kind == "dir" {
                let folder = rawPath.trimmingCharacters(in: CharacterSet(charactersIn: "/"))
                if NotesPathValidator.isValidFolder(folder), seenFolders.insert(folder).inserted { subfolders.append(folder) }
            } else if let row = Self.makeNoteListRow(from: item, rawPath: rawPath, folderPrefix: nil), seenPaths.insert(row.path).inserted {
                rows.append(row)
            }
        }
        if subfolders.count > Self.maxNoteSubfolders { truncated = true }
        for folder in subfolders.prefix(Self.maxNoteSubfolders) {
            do {
                let sub = try await listNotesDirectory(panel: panel, directoryPath: folder)
                if sub.truncated { truncated = true }
                for item in sub.entries {
                    let rawPath = Self.rawNoteEntryPath(item), kind = ((item["kind"] as? String) ?? "").lowercased()
                    guard !rawPath.isEmpty, kind != "directory", kind != "dir",
                          let row = Self.makeNoteListRow(from: item, rawPath: rawPath, folderPrefix: folder),
                          seenPaths.insert(row.path).inserted else { continue }
                    rows.append(row)
                }
            } catch { truncated = true }
        }
        return GoatNoteFeedSnapshot(notes: rows, truncated: truncated, canEdit: false, canStartWork: canOperate, accessState: accessState)
    }

    private func listNotesDirectory(panel: PanelTransportContext, directoryPath: String) async throws -> (entries: [[String: Any]], truncated: Bool) {
        guard panel.remoteMachine == nil else { throw Self.remoteNotesNeedPairing() }
        let payload: [String: Any] = ["cwd": Self.notesRootCwd, "directoryPath": directoryPath]
        let raw = try await performCanonicalRPC(
            environmentID: panel.transportEnvironmentID, method: "workspace_list_entries",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload), clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let listing = (root["workspaceListing"] as? [String: Any]) ?? root
        let entries = (listing["notes"] as? [[String: Any]]) ?? (listing["entries"] as? [[String: Any]]) ?? []
        return (entries, (listing["truncated"] as? Bool) ?? false)
    }

    // MARK: - Read (`notes.read` -> legacy `workspace_read_file` fallback)

    public func readNote(environmentID: String, path: String) async throws -> GoatNoteDocument {
        let panel = try resolvePanelTransport(for: environmentID)
        _ = try requireAttachedSocket(for: panel.transportEnvironmentID)
        do {
            let (raw, _) = try await performNotesHubRPC(environmentID: environmentID, method: NotesHubRPCMethod.read, params: ["path": path])
            try Self.throwIfNotesHubError(raw, defaultMessage: GoatL10n.sourceText("Could not read note."))
            if let doc = Self.parseNotesHubDocumentIfPresent(environmentID: panel.logicalEnvironmentID, fallbackPath: path, rawJSON: raw) {
                if NotesHubCapabilityRegistry.hostRPCSupport(client: self, environmentID: panel.logicalEnvironmentID) == nil {
                    NotesHubCapabilityRegistry.setHostRPCSupport(.supported, client: self, environmentID: panel.logicalEnvironmentID)
                }
                return doc
            }
        } catch {
            guard Self.isUnsupportedNotesRPCError(error) else { throw Self.unwrapNotesRPCError(error) }
        }
        NotesHubCapabilityRegistry.setHostRPCSupport(.unsupported, client: self, environmentID: panel.logicalEnvironmentID)
        guard panel.remoteMachine == nil else { throw Self.remoteNotesNeedPairing() }
        let payload: [String: Any] = ["cwd": Self.notesRootCwd, "relativePath": path]
        let raw = try await performCanonicalRPC(
            environmentID: panel.transportEnvironmentID, method: "workspace_read_file",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload), clientRequestID: UUID().uuidString
        )
        return Self.parseNoteDocument(environmentID: panel.logicalEnvironmentID, path: path, rawJSON: raw)
    }

    // MARK: - Write / Update / Delete (`notes.write`, `notes.update`, `notes.delete`)

    private func canReadNoteFiles(transportEnvironmentID: String) -> Bool {
        let snapshot = frames.botSettings.snapshot(for: transportEnvironmentID)
        guard snapshot.phoneHelloReceived else { return false }
        return snapshot.scopes?.contains("filesystem:read") ?? true
    }

    /// GOAT 2 hosts have no `note-file` asset resource, so the URL is signed as a workspace file under the same notes folder
    /// the note itself is read from. `NoteFilePath` admits only the attachment folder, so nothing else there can be asked for.
    /// Only a directly paired hub can sign it: a hub refuses to relay a file request that names no thread
    /// (`crates/goat2-host-peer/src/remote_panel.rs:108`).
    public func loadNoteFile(environmentID: String, path: String) async throws -> URL {
        guard NoteFilePath.isAttachment(path) else {
            throw GoatCoreError.rpcFailure(message: NotesL10n.noteFileUnavailable())
        }
        let panel = try resolvePanelTransport(for: environmentID)
        guard panel.remoteMachine == nil else { throw GoatCoreError.rpcFailure(message: NotesL10n.noteFileNeedsPairing()) }
        let env = panel.transportEnvironmentID
        let (machine, socket) = try lock.withLock { () throws -> (PersistedPairedMachineRecord, String) in
            guard let machine = pairedMachines[env], let socket = socketIDByEnv[env], !revokedEnvIDs.contains(env) else {
                throw GoatCoreError.environmentOffline(environmentID: env)
            }
            return (machine, socket)
        }
        guard canReadNoteFiles(transportEnvironmentID: env) else {
            throw GoatCoreError.rpcFailure(message: NotesL10n.noteFileNotPermitted())
        }
        let raw = try await performCanonicalRPC(
            environmentID: env, method: "workspace_asset_url",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["cwd": Self.notesRootCwd, "relativePath": path]),
            clientRequestID: UUID().uuidString
        )
        try Task.checkCancellation()
        guard let asset = LiveGoatCoreClientProjections.parseJSONObject(raw)?["assetUrl"] as? [String: Any],
              let assetPath = asset["relativeUrl"] as? String, Self.isSentAttachmentAssetPath(assetPath) else {
            throw GoatCoreError.rpcFailure(message: NotesL10n.noteFileUnavailable())
        }
        let data = try await fetchPinnedPenHttpBytes(
            environmentID: env, machine: machine, socket: socket, requestIDPrefix: "pen-note-file-",
            path: assetPath, errorLabel: "note file", canAccess: { canReadNoteFiles(transportEnvironmentID: env) }
        )
        return try Self.writeCachedWorkspaceMedia(
            data: data, cacheKey: "note\u{0000}\(env)\u{0000}\(panel.logicalEnvironmentID)\u{0000}\(path)",
            originalPath: path, assetPath: assetPath
        )
    }

    public func writeNote(
        environmentID: String, path: String, body: String, status: GoatNoteStatus, baseRevision: String?
    ) async throws -> GoatNoteWriteOutcome {
        let logicalEnvID = try resolvePanelTransport(for: environmentID).logicalEnvironmentID
        let trimmedBase = baseRevision?.trimmingCharacters(in: .whitespacesAndNewlines)
        let payload: [String: Any] = [
            "path": path, "body": body, "status": status.rawValue,
            "baseRevision": (trimmedBase?.isEmpty == false ? trimmedBase! : NSNull()),
        ]
        do {
            let (raw, _) = try await performNotesHubRPC(environmentID: environmentID, method: NotesHubRPCMethod.write, params: payload)
            let container = Self.unwrapNotesContainer(raw)
            if Self.isNoteConflictPayload(container) {
                if let currentObj = container["current"] as? [String: Any],
                   let doc = Self.parseNotesHubDocumentObject(environmentID: logicalEnvID, fallbackPath: path, obj: currentObj) {
                    return .conflict(current: doc)
                }
                return .conflict(current: try await readNote(environmentID: environmentID, path: path))
            }
            if (container["_tag"] as? String) == "NoteError" {
                let reason = (container["reason"] as? String)?.lowercased() ?? ""
                let msg = (container["message"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
                if reason == "exists", let latest = try? await readNote(environmentID: environmentID, path: path) {
                    return .conflict(current: latest)
                }
                let fallback = reason.isEmpty
                    ? GoatL10n.sourceText("Could not save note (error).")
                    : GoatL10n.sourceText("Could not save note (\(reason)).")
                throw GoatCoreError.rpcFailure(message: (msg?.isEmpty == false ? msg! : fallback))
            }
            if let saved = Self.parseNotesHubDocumentIfPresent(
                environmentID: logicalEnvID, fallbackPath: path, rawJSON: raw, fallbackBody: body, fallbackStatus: status
            ) {
                NotesHubCapabilityRegistry.setHostRPCSupport(.supported, client: self, environmentID: logicalEnvID)
                return .saved(saved)
            }
            NotesHubCapabilityRegistry.setHostRPCSupport(.unsupported, client: self, environmentID: logicalEnvID)
            throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Editing standalone notes is not supported by this host yet."))
        } catch {
            if Self.isNoteConflictError(error), let latest = try? await readNote(environmentID: environmentID, path: path) {
                return .conflict(current: latest)
            }
            if Self.isUnsupportedNotesRPCError(error) {
                NotesHubCapabilityRegistry.setHostRPCSupport(.unsupported, client: self, environmentID: logicalEnvID)
                throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Editing standalone notes is not supported by this host yet."))
            }
            throw Self.unwrapNotesRPCError(error)
        }
    }

    public func updateNote(environmentID: String, path: String, pinned: Bool?) async throws -> GoatNoteDocument {
        let logicalEnvID = try resolvePanelTransport(for: environmentID).logicalEnvironmentID
        var payload: [String: Any] = ["path": path]
        if let pinned { payload["pinned"] = pinned }
        do {
            let (raw, _) = try await performNotesHubRPC(environmentID: environmentID, method: NotesHubRPCMethod.update, params: payload)
            try Self.throwIfNotesHubError(raw, defaultMessage: GoatL10n.sourceText("Could not update note."))
            if let doc = Self.parseNotesHubDocumentIfPresent(environmentID: logicalEnvID, fallbackPath: path, rawJSON: raw) {
                NotesHubCapabilityRegistry.setHostRPCSupport(.supported, client: self, environmentID: logicalEnvID)
                return doc
            }
            throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Updating note metadata is not supported by this host yet."))
        } catch {
            if Self.isUnsupportedNotesRPCError(error) {
                throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Updating note metadata is not supported by this host yet."))
            }
            throw Self.unwrapNotesRPCError(error)
        }
    }

    public func deleteNote(environmentID: String, path: String, baseRevision: String?) async throws {
        _ = try resolvePanelTransport(for: environmentID)
        var rev = baseRevision?.trimmingCharacters(in: .whitespacesAndNewlines)
        if rev == nil || rev?.isEmpty == true {
            rev = try? await readNote(environmentID: environmentID, path: path).revision?.trimmingCharacters(in: .whitespacesAndNewlines)
        }
        guard let resolvedRev = rev, !resolvedRev.isEmpty else {
            throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Reload this note before deleting (missing revision)."))
        }
        do {
            let (raw, _) = try await performNotesHubRPC(
                environmentID: environmentID, method: NotesHubRPCMethod.delete, params: ["path": path, "baseRevision": resolvedRev]
            )
            let container = Self.unwrapNotesContainer(raw)
            if Self.isNoteConflictPayload(container) {
                let msg = (container["message"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
                throw GoatCoreError.rpcFailure(message: (msg?.isEmpty == false ? msg! : GoatL10n.sourceText("This note changed on the hub. Reload before deleting.")))
            }
            if (container["_tag"] as? String) == "NoteError" {
                let msg = (container["message"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
                throw GoatCoreError.rpcFailure(message: (msg?.isEmpty == false ? msg! : GoatL10n.sourceText("Could not delete note.")))
            }
            if (container["path"] as? String)?.isEmpty == false || (container["deleted"] as? Bool) == true || (container["ok"] as? Bool) == true { return }
            throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Deleting notes is not supported by this host yet."))
        } catch {
            if Self.isUnsupportedNotesRPCError(error) { throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Deleting notes is not supported by this host yet.")) }
            throw Self.unwrapNotesRPCError(error)
        }
    }

    // MARK: - Work Targets & Start Work

    private func catalogWorkProjects(for hostID: String) -> [GoatNoteWorkProject] {
        frames.catalog.liveProjects(environmentID: hostID).filter { !$0.isArchived }.map {
            GoatNoteWorkProject(id: $0.id, environmentID: $0.environmentID, title: $0.title, workspaceRoot: $0.workspaceRoot)
        }
    }

    public func loadNoteWorkTargets(environmentID: String) async throws -> GoatNoteWorkTargetsSnapshot {
        let envID = try resolvePanelTransport(for: environmentID).logicalEnvironmentID
        let hubLabel = machineDisplayName(for: envID), allModels = frames.catalog.liveModelsByEnvironment()
        if let (raw, _) = try? await performNotesHubRPC(environmentID: environmentID, method: NotesHubRPCMethod.workTargets, params: [:]),
           let parsed = Self.parseNotesWorkTargets(rawJSON: raw, hubEnvID: envID, hubLabel: hubLabel, allModels: allModels) {
            var projectsByHost = parsed.projectsByHost
            for host in parsed.hosts where !host.isHub {
                if let (remoteRaw, _) = try? await performNotesHubRPC(environmentID: environmentID, method: NotesHubRPCMethod.workTargetProjects, params: ["host": host.id]),
                   let remoteProjects = Self.parseNotesWorkTargetProjects(rawJSON: remoteRaw, hostID: host.id) {
                    projectsByHost[host.id] = remoteProjects
                } else {
                    projectsByHost[host.id] = catalogWorkProjects(for: host.id)
                }
            }
            return GoatNoteWorkTargetsSnapshot(hosts: parsed.hosts, projectsByHost: projectsByHost, modelsByHost: parsed.modelsByHost)
        }

        var hosts = [GoatNoteWorkHost(id: envID, label: NotesL10n.thisHubLabel(hubLabel), isHub: true)]
        let connected = lock.withLock { Set(socketIDByEnv.keys) }
        for peer in frames.catalog.liveFleetPeers(connectedTransports: connected) where !peer.isHidden && peer.isEnabled && peer.nodeID != envID {
            hosts.append(GoatNoteWorkHost(id: peer.nodeID, label: peer.label, isHub: false))
        }
        let projectsByHost = Dictionary(uniqueKeysWithValues: hosts.map { ($0.id, catalogWorkProjects(for: $0.id)) })
        let modelsByHost = Dictionary(uniqueKeysWithValues: hosts.map { host in
            (host.id, (allModels[host.id]?.models ?? []).map { GoatNoteWorkModelOption(id: $0.id, label: $0.displayName, providerLabel: $0.providerLabel) })
        })
        return GoatNoteWorkTargetsSnapshot(hosts: hosts, projectsByHost: projectsByHost, modelsByHost: modelsByHost)
    }

    /// Resolves `modelSelection` via R-20A `modelSwitchPlan` so real catalog `providerInstanceId`
    /// is preserved instead of silently downgrading to `"default"` on hydrated hosts.
    private func noteStartWorkModelSelection(modelID: String?, targetEnvID: String) -> [String: Any]? {
        guard let modelID, !modelID.isEmpty, modelID != "default" else { return nil }
        if let plan = try? frames.catalog.planModelSwitch(targetModelID: modelID, environmentID: targetEnvID),
           let obj = LiveGoatCoreClientProjections.parseJSONObject(plan.modelSelectionJSON) {
            return obj
        }
        guard frames.catalog.liveModelsByEnvironment()[targetEnvID]?.models.isEmpty ?? true else { return nil }
        return ["instanceId": "default", "model": modelID]
    }

    public func startWorkFromNote(
        environmentID: String, path: String, targetEnvironmentID: String,
        projectID: String, modelID: String?, clientRequestID: String
    ) async throws -> GoatThreadRef {
        let hubEnvID = try resolvePanelTransport(for: environmentID).logicalEnvironmentID
        let targetEnvID = targetEnvironmentID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? hubEnvID : targetEnvironmentID
        let project = frames.catalog.liveProjects(environmentID: targetEnvID).first(where: { $0.id == projectID })
        let modelSelection = noteStartWorkModelSelection(modelID: modelID, targetEnvID: targetEnvID)

        let targetWire: [String: Any] = (targetEnvID == hubEnvID)
            ? ["type": "hub", "projectId": projectID]
            : ["type": "host", "host": targetEnvID, "projectPath": project?.workspaceRoot ?? projectID]
        var startWorkParams: [String: Any] = ["path": path, "requestId": clientRequestID, "target": targetWire]
        if let modelSelection { startWorkParams["modelSelection"] = modelSelection }
        do {
            let (raw, _) = try await performNotesHubRPC(
                environmentID: environmentID, method: NotesHubRPCMethod.startWork, params: startWorkParams, clientRequestID: clientRequestID
            )
            let container = Self.unwrapNotesContainer(raw)
            if (container["_tag"] as? String) == "NoteError" || (container["error"] as? String) == "NoteError" {
                let reason = (container["reason"] as? String)?.lowercased() ?? ""
                let msg = (container["message"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
                let fallback = reason == "launch_ambiguous"
                    ? GoatL10n.sourceText("Could not confirm whether remote work started. Check the host's threads before retrying.")
                    : GoatL10n.sourceText("Could not start work from this note.")
                throw GoatCoreError.rpcFailure(message: (msg?.isEmpty == false ? msg! : fallback))
            }
            if let tid = (container["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !tid.isEmpty {
                notifyWorkspaceChanged()
                let resolvedHost = (container["host"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
                return GoatThreadRef(environmentId: (resolvedHost?.isEmpty == false ? resolvedHost! : targetEnvID), threadId: tid)
            }
            if !container.isEmpty { throw GoatCoreError.rpcFailure(message: "Host did not return a created thread ID for note launch.") }
        } catch {
            guard Self.isUnsupportedNotesRPCError(error) else { throw Self.unwrapNotesRPCError(error) }
        }

        let noteBody: String
        do { noteBody = try await readNote(environmentID: hubEnvID, path: path).body }
        catch let readError {
            if let draft = GoatNotesOutboxStore.forClient(self).entry(environmentID: hubEnvID, path: path) { noteBody = draft.body }
            else { throw readError }
        }
        let prompt = noteBody.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            ? "Work on note `\(path)`." : "Start work from note `\(path)`:\n\n\(noteBody)"
        let (transportEnvID, remoteMachine) = try resolveNewTaskTransport(for: targetEnvID)
        var params: [String: Any] = [
            "kind": "user", "runtimeMode": ComposerRuntimeMode.fullAccess.rawValue,
            "interactionMode": ComposerInteractionMode.build.rawValue, "text": prompt,
            "title": GoatNoteDocument.defaultTitle(forPath: path),
        ]
        if let remoteMachine { params["machine"] = remoteMachine.wireObject }
        if !projectID.isEmpty { params["projectId"] = projectID }
        if let root = project?.workspaceRoot, !root.isEmpty { params["cwd"] = root }
        if let modelSelection { params["modelSelection"] = modelSelection }
        let raw = try await performCanonicalRPC(
            environmentID: transportEnvID, method: "start_thread",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params), clientRequestID: clientRequestID
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        guard let rawTID = ((root["threadId"] as? String) ?? ((root["thread"] as? [String: Any])?["id"] as? String) ?? (root["id"] as? String))?
            .trimmingCharacters(in: .whitespacesAndNewlines), !rawTID.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Host did not return a created thread ID.")
        }
        notifyWorkspaceChanged()
        return GoatThreadRef(environmentId: targetEnvID, threadId: rawTID)
    }
}
