import Foundation

/// Validated `MachineRef` wire payload matching `closed_optional_machine_ref` (`machine.rs:329-361`).
struct RemoteMachineWireTarget: Sendable, Equatable {
    let nodeID: String
    let name: String

    var wireObject: [String: Any] {
        let cleaned = name
            .unicodeScalars
            .filter { !CharacterSet.controlCharacters.contains($0) }
            .map(String.init)
            .joined()
            .trimmingCharacters(in: .whitespacesAndNewlines)
        let resolvedName = cleaned.isEmpty ? nodeID : String(cleaned.prefix(256))
        return ["nodeId": nodeID, "name": resolvedName]
    }
}

/// Live `GoatCoreNewTaskClient` and `GoatCoreNewTaskFleetClient` implementation for
/// `LiveGoatCoreClient` (Pass 13 `L13-01`), backed by canonical `goat2-contracts` RPCs
/// (`list_refs`, `git_checkout_branch`, `start_thread`, `create_attachment_upload_url`)
/// and live `subscribe_projects` / `subscribe_providers` / `subscribe_fleet` frames.
extension LiveGoatCoreClient: GoatCoreNewTaskFleetClient {
    public func loadNewTaskContext() async throws -> NewTaskContextSnapshot {
        let (pairedEnvs, pairedIDsAndNodes, activeID) = lock.withLock { () -> ([NewTaskEnvironmentOption], Set<String>, String?) in
            var seenIDs = Set<String>()
            let options = machineOrder.enumerated().compactMap { idx, envID -> NewTaskEnvironmentOption? in
                guard let rec = pairedMachines[envID] else { return nil }
                seenIDs.insert(envID)
                seenIDs.insert(rec.nodeID)
                let status = connectionStatusByEnv[envID] ?? .offline
                let phase = Self.composerPhase(for: status)
                let label = frames.hostLabel(for: envID) ?? rec.displayName
                return NewTaskEnvironmentOption(
                    id: envID,
                    label: label,
                    kind: Self.environmentKind(for: label),
                    phase: phase,
                    canOperate: phase == .connected,
                    canWriteSourceControl: phase == .connected,
                    isDefault: envID == activeMachineID || (activeMachineID == nil && idx == 0)
                )
            }
            return (options, seenIDs, activeMachineID)
        }

        let connectedTransports = lock.withLock { Set(socketIDByEnv.keys) }
        let fleetPeers = frames.catalog.liveFleetPeers(connectedTransports: connectedTransports).compactMap { peer -> NewTaskEnvironmentOption? in
            guard !peer.isHidden, peer.isEnabled, !pairedIDsAndNodes.contains(peer.nodeID) else { return nil }
            let transportOnline = connectedTransports.contains(peer.transportEnvironmentID)
            let stateLower = peer.state.lowercased()
            let phase: ComposerConnectionPhase = {
                if !transportOnline || !peer.isEnabled { return .offline }
                if peer.isOnline || stateLower == "online" || stateLower == "connected" { return .connected }
                if stateLower == "connecting" || stateLower == "reconnecting" || stateLower == "starting" || stateLower == "waking" {
                    return .connecting
                }
                return .offline
            }()
            let connected = phase == .connected
            return NewTaskEnvironmentOption(
                id: peer.nodeID,
                label: peer.label,
                kind: Self.environmentKind(for: peer.label),
                phase: phase,
                canOperate: connected,
                canWriteSourceControl: connected,
                isDefault: peer.nodeID == activeID
            )
        }

        let projects: [NewTaskProjectOption] = frames.catalog.liveProjects().map { proj in
            NewTaskProjectOption(
                id: proj.id,
                environmentId: proj.environmentID,
                title: proj.title,
                workspaceRoot: proj.workspaceRoot,
                isGitRepository: proj.isGitRepository,
                repositoryIdentity: proj.repositoryIdentity,
                isPinned: proj.isPinned,
                isScratch: proj.isScratch,
                isArchived: proj.isArchived,
                cloneState: .none,
                defaultModelID: proj.defaultModelID
            )
        }

        let modelsByEnv = frames.catalog.liveModelsByEnvironment()
        let hasConnectedHost = (pairedEnvs + fleetPeers).contains(where: \.isConnected)
        return NewTaskContextSnapshot(
            environments: pairedEnvs + fleetPeers,
            projects: projects,
            modelsByEnvironment: modelsByEnv,
            supportsAttachmentImport: hasConnectedHost,
            maxAttachments: 10
        )
    }

    public func openScratchLocation(environmentId: String) async throws -> NewTaskStartLocation {
        let envID = try requireExplicitEnvironmentID(environmentId)
        let connected = lock.withLock { Set(socketIDByEnv.keys) }
        let known = lock.withLock { pairedMachines[envID] != nil }
            || frames.catalog.fleetPeer(nodeID: envID, connectedTransports: connected) != nil
        guard known else {
            throw GoatCoreError.environmentOffline(environmentID: envID)
        }
        if let existingScratch = frames.catalog.liveProjects(environmentID: envID).first(where: \.isScratch) {
            return NewTaskStartLocation(
                environmentId: envID,
                projectId: existingScratch.id,
                cwd: existingScratch.workspaceRoot.isEmpty ? "~" : existingScratch.workspaceRoot
            )
        }
        return NewTaskStartLocation(
            environmentId: envID,
            projectId: newTaskNoProjectStartLocationID,
            cwd: "~"
        )
    }

    public func loadNewTaskBranches(
        environmentId: String,
        cwd: String,
        query: String,
        refKind: NewTaskRefKind,
        cursor: Int?,
        refresh: Bool
    ) async throws -> NewTaskBranchPage {
        let (transportEnvID, remoteMachine) = try resolveNewTaskTransport(for: environmentId)
        var params: [String: Any] = [
            "cwd": cwd,
            "refKind": refKind.rawValue,
            "refresh": refresh,
        ]
        let trimmedQuery = query.trimmingCharacters(in: .whitespacesAndNewlines)
        if !trimmedQuery.isEmpty {
            params["query"] = trimmedQuery
        }
        if let cursor, cursor >= 0 {
            params["cursor"] = cursor
        }
        if let remoteMachine {
            params["machine"] = remoteMachine.wireObject
        }

        let raw = try await performCanonicalRPC(
            environmentID: transportEnvID,
            method: "list_refs",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: UUID().uuidString
        )
        return Self.parseBranchPage(from: raw)
    }

    public func switchNewTaskBranch(environmentId: String, cwd: String, refName: String) async throws -> String? {
        let (transportEnvID, remoteMachine) = try resolveNewTaskTransport(for: environmentId)
        var params: [String: Any] = [
            "cwd": cwd,
            "branch": refName,
        ]
        if let remoteMachine {
            params["machine"] = remoteMachine.wireObject
        }
        let raw = try await performCanonicalRPC(
            environmentID: transportEnvID,
            method: "git_checkout_branch",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: UUID().uuidString
        )
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(raw) else { return nil }
        let container = (root["gitCheckoutBranch"] as? [String: Any]) ?? root
        return (container["branch"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    public func enqueueNewThread(_ request: NewTaskEnqueueRequest) async throws -> GoatThreadRef {
        if let existing = try await newThreadEnqueueStatus(messageId: request.messageId) {
            return existing
        }
        let envID = try requireExplicitEnvironmentID(request.environmentId)
        let isOnline = lock.withLock { socketIDByEnv[envID] != nil }

        if isOnline {
            var uploaded: [NewTaskUploadedAttachment] = []
            uploaded.reserveCapacity(request.attachments.count)
            for item in request.attachments {
                let done = try await uploadDraftAttachment(
                    transportEnvironmentId: envID,
                    attachment: item,
                    progress: { _ in }
                )
                uploaded.append(done)
            }
            let params = try buildStartThreadParams(
                environmentID: envID,
                transportEnvironmentID: envID,
                remoteMachine: nil,
                projectId: request.projectId,
                cwd: request.cwd,
                workspace: request.workspace,
                configuration: request.configuration,
                text: request.text,
                uploadedAttachments: uploaded
            )
            let payloadJSON = LiveGoatCoreClientProjections.encodeJSON(params)
            let rpcJSON = try await performCanonicalRPC(
                environmentID: envID,
                method: "start_thread",
                paramsJSON: payloadJSON,
                clientRequestID: request.commandId
            )
            let resolvedThreadID = Self.extractThreadID(from: rpcJSON) ?? request.threadId
            let ref = GoatThreadRef(environmentId: envID, threadId: resolvedThreadID)
            let scoped = HostScopedThreadID.format(environmentID: envID, threadID: resolvedThreadID)
            let models = frames.catalog.liveModelsByEnvironment()[envID]?.models ?? []
            let enrichedConfig = LiveThreadEngineConfig.enrichLabel(for: request.configuration, availableModels: models)
            lock.withLock {
                newThreadEnqueuedByMessageID[request.messageId] = ref
                composerConfigByScopedThread[scoped] = enrichedConfig
            }
            frames.catalog.setComposerConfigBaseline(nil, forScopedThread: scoped)
            notifyWorkspaceChanged()
            return ref
        }

        // Offline enqueue: attachments require an online Pen tunnel upload first (never drop them silently).
        guard request.attachments.isEmpty else {
            throw GoatCoreError.environmentOffline(environmentID: envID)
        }
        let params = try buildStartThreadParams(
            environmentID: envID,
            transportEnvironmentID: envID,
            remoteMachine: nil,
            projectId: request.projectId,
            cwd: request.cwd,
            workspace: request.workspace,
            configuration: request.configuration,
            text: request.text,
            uploadedAttachments: []
        )
        let payloadJSON = LiveGoatCoreClientProjections.encodeJSON(params)
        let entryID = Self.newThreadOutboxEntryID(messageId: request.messageId)
        _ = try bridge.enqueueOutbox(
            entryID: entryID,
            clientRequestID: request.commandId,
            environmentID: envID,
            scopeID: request.threadId,
            kind: .threadMessage,
            payloadJSON: payloadJSON,
            attachmentPaths: []
        )
        invalidateOutboxEmptyCache(for: envID)
        let ref = GoatThreadRef(environmentId: envID, threadId: request.threadId)
        let scoped = HostScopedThreadID.format(environmentID: envID, threadID: request.threadId)
        let models = frames.catalog.liveModelsByEnvironment()[envID]?.models ?? []
        let enrichedConfig = LiveThreadEngineConfig.enrichLabel(for: request.configuration, availableModels: models)
        lock.withLock {
            newThreadEnqueuedByMessageID[request.messageId] = ref
            composerConfigByScopedThread[scoped] = enrichedConfig
        }
        frames.catalog.setComposerConfigBaseline(nil, forScopedThread: scoped)
        notifyPendingOutboxChanged()
        notifyWorkspaceChanged()
        return ref
    }

    public func newThreadEnqueueStatus(messageId: String) async throws -> GoatThreadRef? {
        if let cached = lock.withLock({ newThreadEnqueuedByMessageID[messageId] }) {
            return cached
        }
        let targetEntryID = Self.newThreadOutboxEntryID(messageId: messageId)
        guard let match = try newThreadOutboxRecord(entryID: targetEntryID) else { return nil }
        let ref = GoatThreadRef(environmentId: match.environmentID, threadId: match.scopeID)
        lock.withLock { newThreadEnqueuedByMessageID[messageId] = ref }
        return ref
    }

    func newThreadOutboxRecord(entryID: String) throws -> NativeOutboxEntryRecord? {
        let envIDs = lock.withLock { machineOrder }
        for envID in envIDs {
            let entries = try bridge.listOutbox(environmentID: envID, scopeID: "")
            if let match = entries.first(where: {
                $0.environmentID == envID && $0.kind == .threadMessage && $0.entryID == entryID
            }) {
                return match
            }
        }
        return nil
    }

    public var projectsManagerClient: (any ProjectsManagerClient)? {
        LiveProjectsManagerClient(client: self)
    }

    // MARK: - GoatCoreNewTaskFleetClient

    public func fleetTarget(environmentId: String) -> NewTaskFleetTarget? {
        let trimmed = environmentId.trimmingCharacters(in: .whitespacesAndNewlines)
        let connected = lock.withLock { Set(socketIDByEnv.keys) }
        guard !trimmed.isEmpty,
              let peer = frames.catalog.fleetPeer(nodeID: trimmed, connectedTransports: connected) else { return nil }
        return NewTaskFleetTarget(
            environmentId: peer.nodeID,
            machineLabel: peer.label,
            transportEnvironmentId: peer.transportEnvironmentID
        )
    }

    public func openFleetMachine(environmentId: String) async throws -> [NewTaskProjectOption] {
        let envID = try requireExplicitEnvironmentID(environmentId)
        let isPaired = lock.withLock { pairedMachines[envID] != nil }
        if isPaired {
            return frames.catalog.liveProjects(environmentID: envID)
                .filter { !$0.isArchived }
                .map(Self.projectOption(from:))
        }
        let connected = lock.withLock { Set(socketIDByEnv.keys) }
        guard let peer = frames.catalog.fleetPeer(nodeID: envID, connectedTransports: connected) else {
            throw GoatCoreError.environmentOffline(environmentID: envID)
        }
        let remoteMachine = RemoteMachineWireTarget(nodeID: peer.nodeID, name: peer.label)
        // Best-effort machine focus interest so idle Pen links wake promptly
        // (`crates/goat2-contracts/src/subscribe/client_frame_machines.rs:46-57` closed schema).
        let interestFrame = LiveGoatCoreClientProjections.encodeJSON([
            "type": "set_machine_interest",
            "reqId": UUID().uuidString,
            "clientRequestId": UUID().uuidString,
            "machine": remoteMachine.wireObject,
            "level": "focus",
        ])
        try? sendFireAndForgetFrame(environmentID: peer.transportEnvironmentID, frameJSON: interestFrame)

        let raw = try await performCanonicalRPC(
            environmentID: peer.transportEnvironmentID,
            method: "get_machine_new_thread_options",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["machine": remoteMachine.wireObject]),
            clientRequestID: UUID().uuidString,
            timeoutMs: 10_000
        )
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(raw) else {
            return []
        }
        let valueObj = (root["value"] as? [String: Any]) ?? root
        let optionsObj = (valueObj["machineNewThreadOptions"] as? [String: Any])
            ?? (root["machineNewThreadOptions"] as? [String: Any])
            ?? valueObj

        let worktreeProjectIDs = Set((optionsObj["worktreeProjectIds"] as? [String]) ?? [])
        let rawProjects = (optionsObj["projects"] as? [[String: Any]]) ?? []
        var details: [LiveProjectDetail] = []
        details.reserveCapacity(rawProjects.count)
        for obj in rawProjects {
            guard let id = (obj["id"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !id.isEmpty else {
                continue
            }
            let archivedAt = (obj["archivedAt"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
            if (archivedAt?.isEmpty == false) || (obj["archived"] as? Bool) == true {
                continue
            }
            let workspaceRoot = ((obj["workspaceRoot"] as? String) ?? (obj["root"] as? String) ?? "")
                .trimmingCharacters(in: .whitespacesAndNewlines)
            let rawTitle = ((obj["title"] as? String) ?? (obj["name"] as? String))?
                .trimmingCharacters(in: .whitespacesAndNewlines)
            let fallbackName = workspaceRoot.isEmpty ? id : URL(fileURLWithPath: workspaceRoot).lastPathComponent
            let title = (rawTitle?.isEmpty == false ? rawTitle! : fallbackName)
            let repoIdentity = (((obj["repositoryIdentity"] as? [String: Any])?["canonicalKey"] as? String)
                ?? (obj["repositoryIdentity"] as? String))?
                .trimmingCharacters(in: .whitespacesAndNewlines)
            let defaultModelID = ((obj["defaultModelSelection"] as? [String: Any])?["model"] as? String)?
                .trimmingCharacters(in: .whitespacesAndNewlines)
            let isPinned = ((obj["pinnedAt"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty == false)
                || (obj["pinned"] as? Bool) == true
            let isScratch = (obj["isScratch"] as? Bool) ?? (id == newTaskNoProjectStartLocationID)
            let isGit = worktreeProjectIDs.contains(id) || (obj["isGitRepository"] as? Bool) ?? false
            details.append(LiveProjectDetail(
                id: id,
                environmentID: peer.nodeID,
                title: title,
                workspaceRoot: workspaceRoot,
                repositoryIdentity: repoIdentity?.isEmpty == false ? repoIdentity : nil,
                isPinned: isPinned,
                isArchived: false,
                isScratch: isScratch,
                isGitRepository: isGit,
                defaultModelID: defaultModelID?.isEmpty == false ? defaultModelID : nil,
                threadEnvMode: .local,
                submoduleMode: .inherit
            ))
        }
        frames.catalog.recordOpenedFleetProjects(details, forNodeID: peer.nodeID)

        if let providers = optionsObj["providers"] as? [[String: Any]], !providers.isEmpty {
            let providerPayload: [String: Any] = [
                "providers": providers,
                "machine": remoteMachine.wireObject,
            ]
            frames.catalog.updateProviders(from: providerPayload, environmentID: peer.transportEnvironmentID)
            _ = frames.threadList.updateProviders(from: providerPayload, environmentID: peer.transportEnvironmentID)
        }
        notifyWorkspaceChanged()
        return details.map(Self.projectOption(from:))
    }

    private static func projectOption(from proj: LiveProjectDetail) -> NewTaskProjectOption {
        NewTaskProjectOption(
            id: proj.id,
            environmentId: proj.environmentID,
            title: proj.title,
            workspaceRoot: proj.workspaceRoot,
            isGitRepository: proj.isGitRepository,
            repositoryIdentity: proj.repositoryIdentity,
            isPinned: proj.isPinned,
            isScratch: proj.isScratch,
            isArchived: proj.isArchived,
            cloneState: .none,
            defaultModelID: proj.defaultModelID
        )
    }

    public func startFleetThread(_ request: NewTaskFleetStartRequest) async throws -> GoatThreadRef {
        let transportEnvID = try requireExplicitEnvironmentID(request.transportEnvironmentId)
        let remoteNodeID = try requireExplicitEnvironmentID(request.environmentId)
        let connected = lock.withLock { Set(socketIDByEnv.keys) }
        let peerLabel = frames.catalog.fleetPeer(nodeID: remoteNodeID, connectedTransports: connected)?.label
        let reqLabel = request.machineLabel.trimmingCharacters(in: .whitespacesAndNewlines)
        let remoteLabel = peerLabel ?? (reqLabel.isEmpty ? remoteNodeID : reqLabel)
        let remoteMachine = RemoteMachineWireTarget(nodeID: remoteNodeID, name: remoteLabel)
        let params = try buildStartThreadParams(
            environmentID: remoteNodeID,
            transportEnvironmentID: transportEnvID,
            remoteMachine: remoteMachine,
            projectId: request.projectId,
            cwd: request.cwd,
            workspace: request.workspace,
            configuration: request.configuration,
            text: request.text,
            uploadedAttachments: request.uploadedAttachments
        )
        do {
            let rpcJSON = try await performCanonicalRPCWithStructuredError(
                environmentID: transportEnvID,
                method: "start_thread",
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
                clientRequestID: request.commandId
            )
            let resolvedID = Self.extractThreadID(from: rpcJSON) ?? request.threadId
            let scoped = HostScopedThreadID.format(environmentID: remoteNodeID, threadID: resolvedID)
            let models = frames.catalog.liveModelsByEnvironment()[remoteNodeID]?.models ?? []
            let enrichedConfig = LiveThreadEngineConfig.enrichLabel(for: request.configuration, availableModels: models)
            // Seed a provisional relayed lifecycle record immediately so post-create navigation
            // (`resolveReadPageTarget`, `ensureThreadSubscribed`) routes via `transportEnvID`
            // even before `card_changed` arrives from the relaying hub.
            let provisional = LiveThreadCardLifecycleRecord(
                transportEnvironmentID: transportEnvID,
                rawThreadID: resolvedID,
                appliedSeq: 0,
                settled: false,
                snoozedUntil: nil,
                snoozedAtMs: nil,
                wokeAt: nil,
                wokeAtMs: nil,
                unread: false,
                openAsks: 0,
                isWorking: true,
                isWaiting: false,
                needsInput: false,
                hasOpenApprovalOrOtherRequest: false,
                hasChildAttention: false,
                isQueuedOnHost: false,
                needsYouAtMs: nil,
                latestFailedAtMs: nil,
                latestUserMessageAtMs: nil,
                latestRunCompletedAtMs: nil,
                updatedAtMs: Int64(Date().timeIntervalSince1970 * 1000.0),
                branch: request.workspace.branch?.name,
                remoteMachineNodeID: remoteNodeID,
                remoteMachineName: remoteLabel,
                autoSettleDisabled: false,
                providerInstanceID: frames.catalog.providerInstanceID(forModelID: request.configuration.modelID, environmentID: remoteNodeID)
            )
            frames.seedProvisionalLifecycle(provisional, forScopedID: scoped)
            lock.withLock {
                composerConfigByScopedThread[scoped] = enrichedConfig
            }
            frames.catalog.setComposerConfigBaseline(nil, forScopedThread: scoped)
            notifyWorkspaceChanged()
            return GoatThreadRef(environmentId: remoteNodeID, threadId: resolvedID)
        } catch let err as LiveStructuredRPCError {
            let reason = err.reason.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            let lowerMsg = err.message.lowercased()
            if reason == "unknown_outcome"
                || reason == "no_answer"
                || reason == "timeout"
                || lowerMsg.contains("unknown_outcome")
                || lowerMsg.contains("no_answer")
                || lowerMsg.contains("timed out") {
                throw NewTaskFleetStartError.unknownOutcome(err.message)
            }
            throw NewTaskFleetStartError.refused(err.message)
        } catch let error as GoatCoreError {
            switch error {
            case .environmentOffline:
                throw NewTaskFleetStartError.unknownOutcome(error.localizedDescription)
            case .rpcFailure(let msg):
                let lower = msg.lowercased()
                if lower.contains("timed out") || lower.contains("unknown_outcome") || lower.contains("no_answer") {
                    throw NewTaskFleetStartError.unknownOutcome(msg)
                }
                throw NewTaskFleetStartError.refused(msg)
            default:
                throw NewTaskFleetStartError.refused(error.localizedDescription)
            }
        } catch {
            throw NewTaskFleetStartError.unknownOutcome(error.localizedDescription)
        }
    }

    // MARK: - Helpers

    func requireExplicitEnvironmentID(_ explicit: String) throws -> String {
        let trimmed = explicit.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            throw GoatCoreError.environmentOffline(environmentID: "")
        }
        return trimmed
    }

    func resolveNewTaskTransport(for environmentID: String) throws -> (transportEnvironmentID: String, remoteMachine: RemoteMachineWireTarget?) {
        let envID = try requireExplicitEnvironmentID(environmentID)
        let (isPaired, connected) = lock.withLock { (pairedMachines[envID] != nil, Set(socketIDByEnv.keys)) }
        if isPaired {
            return (envID, nil)
        }
        if let peer = frames.catalog.fleetPeer(nodeID: envID, connectedTransports: connected) {
            return (peer.transportEnvironmentID, RemoteMachineWireTarget(nodeID: peer.nodeID, name: peer.label))
        }
        throw GoatCoreError.environmentOffline(environmentID: envID)
    }

    private func buildStartThreadParams(
        environmentID: String,
        transportEnvironmentID: String,
        remoteMachine: RemoteMachineWireTarget?,
        projectId: String,
        cwd: String?,
        workspace: NewTaskWorkspaceSelection,
        configuration: ComposerConfiguration,
        text: String,
        uploadedAttachments: [NewTaskUploadedAttachment]
    ) throws -> [String: Any] {
        var params: [String: Any] = [
            "kind": "user",
            "runtimeMode": configuration.runtimeMode.rawValue,
            "interactionMode": configuration.interactionMode.rawValue,
        ]
        let trimmedText = text.trimmingCharacters(in: .whitespacesAndNewlines)
        if !trimmedText.isEmpty {
            params["text"] = trimmedText
        }
        let titleAttachments: [LiveThreadTitleSeed.AttachmentInput] = uploadedAttachments.map { att in
            let meta = cachedUploadedAttachmentMetadata(
                environmentID: att.transportEnvironmentId.isEmpty ? transportEnvironmentID : att.transportEnvironmentId,
                uploadedAttachmentID: att.uploadedAttachmentId
            )
            let wireType = meta?.type ?? (att.mimeType.lowercased().hasPrefix("image/") ? "image" : "file")
            let name = meta?.name ?? att.fileName
            return LiveThreadTitleSeed.AttachmentInput(type: wireType, name: name)
        }
        params["title"] = LiveThreadTitleSeed.derive(text: text, attachments: titleAttachments)
        if let remoteMachine {
            params["machine"] = remoteMachine.wireObject
        }
        if !projectId.isEmpty && projectId != newTaskNoProjectStartLocationID {
            params["projectId"] = projectId
        }
        if let resolvedCwd = (workspace.worktreePath ?? cwd)?.trimmingCharacters(in: .whitespacesAndNewlines),
           !resolvedCwd.isEmpty {
            params["cwd"] = resolvedCwd
        }
        if !configuration.modelID.isEmpty, configuration.modelID != "default" {
            let lookupEnv = remoteMachine?.nodeID ?? environmentID
            let instanceID = frames.catalog.providerInstanceID(forModelID: configuration.modelID, environmentID: lookupEnv) ?? "default"
            var selection: [String: Any] = [
                "instanceId": instanceID,
                "model": configuration.modelID,
            ]
            if !configuration.optionSelections.isEmpty {
                selection["options"] = configuration.optionSelections.map { opt -> [String: Any] in
                    let encodedValue: Any = switch opt.value {
                    case .string(let s): s
                    case .bool(let b): b
                    }
                    return ["id": opt.id, "value": encodedValue]
                }
            }
            params["modelSelection"] = selection
        }
        if let wtPath = workspace.worktreePath?.trimmingCharacters(in: .whitespacesAndNewlines), !wtPath.isEmpty {
            var strategy: [String: Any] = ["type": "existing_worktree", "worktreePath": wtPath]
            if let branchName = workspace.branch?.name, !branchName.isEmpty {
                strategy["branch"] = branchName
            }
            params["workspaceStrategy"] = strategy
        } else {
            switch workspace.mode {
            case .local:
                var strategy: [String: Any] = ["type": "root"]
                // RN `use-new-task-fleet.ts:171-174,224-228`: remote fleet machines stay on their
                // current checkout in local mode (never send `branch` for relayed fleet local starts).
                if remoteMachine == nil, let branchName = workspace.branch?.name, !branchName.isEmpty {
                    strategy["branch"] = branchName
                }
                params["workspaceStrategy"] = strategy
            case .worktree:
                var strategy: [String: Any] = ["type": "worktree"]
                if let branchName = workspace.branch?.name, !branchName.isEmpty {
                    strategy["baseRef"] = branchName
                }
                if workspace.startFromOrigin {
                    strategy["startFromOrigin"] = true
                }
                params["workspaceStrategy"] = strategy
            }
        }
        if !uploadedAttachments.isEmpty {
            params["attachments"] = try uploadedAttachments.map { att -> [String: Any] in
                guard let meta = cachedUploadedAttachmentMetadata(
                    environmentID: att.transportEnvironmentId.isEmpty ? transportEnvironmentID : att.transportEnvironmentId,
                    uploadedAttachmentID: att.uploadedAttachmentId
                ) else {
                    throw GoatCoreError.rpcFailure(message: "Upload metadata for '\(att.fileName)' is missing; attach it again.")
                }
                return meta.wireDictionary()
            }
        }
        return params
    }

    static func newThreadOutboxEntryID(messageId: String) -> String {
        "new-thread-\(messageId)"
    }

    private static func extractThreadID(from rawJSON: String?) -> String? {
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(rawJSON) else { return nil }
        if let direct = (root["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !direct.isEmpty {
            return direct
        }
        if let threadObj = root["thread"] as? [String: Any],
           let nested = (threadObj["id"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !nested.isEmpty {
            return nested
        }
        return (root["id"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private static func parseBranchPage(from rawJSON: String?) -> NewTaskBranchPage {
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(rawJSON) else {
            return NewTaskBranchPage(refs: [], nextCursor: nil, isAtRepositoryRoot: nil)
        }
        let container = (root["listRefs"] as? [String: Any]) ?? root
        let rawRefs = (container["refs"] as? [[String: Any]]) ?? []
        let refs: [NewTaskBranchRef] = rawRefs.compactMap { obj in
            guard let name = (obj["name"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !name.isEmpty else {
                return nil
            }
            return NewTaskBranchRef(
                name: name,
                isRemote: (obj["isRemote"] as? Bool) ?? false,
                remoteName: obj["remoteName"] as? String,
                upstreamRef: obj["upstreamRef"] as? String,
                current: (obj["current"] as? Bool) ?? false,
                worktreePath: obj["worktreePath"] as? String,
                isDefault: (obj["isDefault"] as? Bool) ?? false
            )
        }
        let nextCursor = (container["nextCursor"] as? Int)
            ?? (container["nextCursor"] as? NSNumber)?.intValue
        let isAtRoot = container["isAtRepositoryRoot"] as? Bool
        return NewTaskBranchPage(refs: refs, nextCursor: nextCursor, isAtRepositoryRoot: isAtRoot)
    }

    private static func composerPhase(for status: MachineConnectionStatus) -> ComposerConnectionPhase {
        switch status {
        case .online: return .connected
        case .connecting: return .connecting
        case .degraded: return .reconnecting
        case .offline: return .offline
        case .authExpired: return .refused
        }
    }

    private static func environmentKind(for label: String) -> NewTaskEnvironmentOption.Kind {
        let lower = label.lowercased()
        if lower.contains("book") || lower.contains("mbp") || lower.contains("laptop") { return .laptop }
        if lower.contains("linux") || lower.contains("server") || lower.contains("oracle") { return .server }
        if lower.contains("cloud") { return .cloud }
        return .desktop
    }
}
