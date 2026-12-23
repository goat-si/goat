import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

struct RemoteMachineWireTarget: Sendable, Equatable {
    let nodeID, name: String
    var wireObject: [String: Any] {
        let cleaned = String(name.unicodeScalars.filter { !CharacterSet.controlCharacters.contains($0) }).trimmingCharacters(in: .whitespacesAndNewlines)
        return ["nodeId": nodeID, "name": cleaned.isEmpty ? nodeID : String(cleaned.prefix(256))]
    }
}

public struct NewTaskDraftNormalizationRequest: Sendable, Equatable {
    public let draftID, text: String
    public let attachmentIDs: [String]
    public let revision: Int
    public let pendingSubmission: NewTaskPendingSubmission?
    public init(draftID: String, text: String, attachmentIDs: [String] = [], revision: Int = 0, pendingSubmission: NewTaskPendingSubmission? = nil) {
        self.draftID = draftID; self.text = text; self.attachmentIDs = attachmentIDs; self.revision = revision; self.pendingSubmission = pendingSubmission
    }
}

public struct NewTaskDraftNormalizationResult: Sendable, Equatable {
    public let draftID, trimmedText: String
    public let hasContent, submissionUnchanged: Bool
}

public struct NewTaskSendGateRequest: Sendable, Equatable {
    public let draftID, text: String
    public let hasProject, isFleetDraft, isCloneBlocking, isSubmitting, isVoiceRecording, isCheckingOut, hydrationFailed, isEnvironmentConnected, canOperate, isGitRepository, hasEffectiveSelection: Bool
    public let attachmentCount, failedAttachmentCount, pendingFleetAttachmentCount: Int
    public let workspaceMode: NewTaskWorkspaceMode
    public let branch, unavailableReason: String?

    public init(
        draftID: String, hasProject: Bool, text: String, attachmentCount: Int, failedAttachmentCount: Int,
        pendingFleetAttachmentCount: Int, isFleetDraft: Bool, isCloneBlocking: Bool, isSubmitting: Bool,
        isVoiceRecording: Bool, isCheckingOut: Bool, hydrationFailed: Bool, isEnvironmentConnected: Bool,
        canOperate: Bool, workspaceMode: NewTaskWorkspaceMode, branch: String?, isGitRepository: Bool,
        hasEffectiveSelection: Bool, unavailableReason: String?
    ) {
        self.draftID = draftID; self.hasProject = hasProject; self.text = text; self.attachmentCount = attachmentCount
        self.failedAttachmentCount = failedAttachmentCount; self.pendingFleetAttachmentCount = pendingFleetAttachmentCount
        self.isFleetDraft = isFleetDraft; self.isCloneBlocking = isCloneBlocking; self.isSubmitting = isSubmitting
        self.isVoiceRecording = isVoiceRecording; self.isCheckingOut = isCheckingOut; self.hydrationFailed = hydrationFailed
        self.isEnvironmentConnected = isEnvironmentConnected; self.canOperate = canOperate; self.workspaceMode = workspaceMode
        self.branch = branch; self.isGitRepository = isGitRepository; self.hasEffectiveSelection = hasEffectiveSelection
        self.unavailableReason = unavailableReason
    }
}

public struct NewTaskSendGateDecision: Sendable, Equatable {
    public let allowed: Bool
    public let blockReason: String?
}

/// Live `GoatCoreNewTaskClient` and `GoatCoreNewTaskFleetClient` wired to `ConversationFindHandle`.
extension LiveGoatCoreClient: GoatCoreNewTaskFleetClient {
    #if canImport(GoatClientCore)
    private static let newTaskFindHandle = GoatClientCore.ConversationFindHandle()
    #endif

    public static func normalizeNewTaskDraft(_ request: NewTaskDraftNormalizationRequest) -> NewTaskDraftNormalizationResult {
        #if canImport(GoatClientCore)
        var payload: [String: Any] = ["draftId": request.draftID, "text": request.text, "attachmentIds": request.attachmentIDs, "revision": request.revision, "modelContext": ["catalogLoaded": false]]
        if let p = request.pendingSubmission {
            var po: [String: Any] = ["threadId": p.threadId, "commandId": p.commandId, "messageId": p.messageId, "revision": p.revision]
            if let s = p.submittedText { po["submittedText"] = s }; if let ids = p.submittedAttachmentIDs { po["submittedAttachmentIds"] = ids }
            payload["pendingSubmission"] = po
        }
        if let raw = try? newTaskFindHandle.normalizeNewTaskDraftJson(draftEnvelopeJson: LiveConversationFindEngine.encodeV1Envelope(payload)),
           let env = try? LiveConversationFindEngine.decodeV1Payload(raw) {
            return NewTaskDraftNormalizationResult(
                draftID: (env["draftId"] as? String) ?? request.draftID,
                trimmedText: (env["trimmedText"] as? String) ?? request.text.trimmingCharacters(in: .whitespacesAndNewlines),
                hasContent: (env["hasContent"] as? Bool) ?? false,
                submissionUnchanged: (env["submissionUnchanged"] as? Bool) ?? false
            )
        }
        #endif
        let trimmed = request.text.trimmingCharacters(in: .whitespacesAndNewlines)
        let unchanged = request.pendingSubmission.map { p in
            p.submittedText.map { request.text == $0 && request.attachmentIDs == (p.submittedAttachmentIDs ?? []) } ?? (request.revision == p.revision)
        } ?? false
        return NewTaskDraftNormalizationResult(draftID: request.draftID, trimmedText: trimmed, hasContent: !trimmed.isEmpty || !request.attachmentIDs.isEmpty, submissionUnchanged: unchanged)
    }

    public static func resolveNewTaskSendGate(_ request: NewTaskSendGateRequest) -> NewTaskSendGateDecision {
        #if canImport(GoatClientCore)
        var payload: [String: Any] = [
            "draftId": request.draftID, "hasProject": request.hasProject, "text": request.text,
            "attachmentCount": request.attachmentCount, "failedAttachmentCount": request.failedAttachmentCount,
            "pendingFleetAttachmentCount": request.pendingFleetAttachmentCount, "isFleetDraft": request.isFleetDraft,
            "isCloneBlocking": request.isCloneBlocking, "isSubmitting": request.isSubmitting,
            "isVoiceRecording": request.isVoiceRecording, "isCheckingOut": request.isCheckingOut,
            "hydrationFailed": request.hydrationFailed, "isEnvironmentConnected": request.isEnvironmentConnected,
            "canOperate": request.canOperate, "workspaceMode": request.workspaceMode == .worktree ? "worktree" : "local",
            "isGitRepository": request.isGitRepository, "hasEffectiveSelection": request.hasEffectiveSelection,
        ]
        if let b = request.branch { payload["branch"] = b }
        if let rawReason = request.unavailableReason?.trimmedNonEmpty {
            let normalizedReason: String = switch rawReason {
            case "disabledForProject", "disabled_for_project": "disabled_for_project"
            case "antigravityUnavailable", "antigravity_unavailable": "antigravity_unavailable"
            default: "disabled_for_project"
            }
            payload["unavailableReason"] = normalizedReason
        }
        if let raw = try? newTaskFindHandle.resolveNewTaskSendGateJson(gateEnvelopeJson: LiveConversationFindEngine.encodeV1Envelope(payload)),
           let env = try? LiveConversationFindEngine.decodeV1Payload(raw) {
            return NewTaskSendGateDecision(allowed: (env["allowed"] as? Bool) ?? false, blockReason: env["blockReason"] as? String)
        }
        #endif
        let attBlock: String? = request.attachmentCount > 0 ? (request.failedAttachmentCount > 0 ? "Retry or remove the failed attachment" : (request.isFleetDraft && request.pendingFleetAttachmentCount > 0 ? "Uploading attachments…" : nil)) : nil
        let block: String? = request.isCloneBlocking ? "Wait for the project clone to finish." : request.isSubmitting ? "Starting the thread…"
            : (request.workspaceMode == .worktree && ((request.branch?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ?? true) || !request.isGitRepository)) ? "Choose a base branch before creating a worktree." : attBlock
        let allowed = !request.draftID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && request.hasProject && !request.isCloneBlocking
            && !(request.isSubmitting || request.isVoiceRecording || request.isCheckingOut || request.hydrationFailed)
            && (!request.isEnvironmentConnected || request.canOperate) && block == nil && request.hasEffectiveSelection
            && (!request.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || request.attachmentCount > 0)
            && (!request.isEnvironmentConnected || request.unavailableReason == nil)
        return NewTaskSendGateDecision(allowed: allowed, blockReason: block)
    }

    public func loadNewTaskContext() async throws -> NewTaskContextSnapshot {
        // Runs at every launch and after every connection change.
        recoverInterruptedUploads()
        let (pairedEnvs, seenIDs) = lock.withLock { () -> ([NewTaskEnvironmentOption], Set<String>) in
            var seen = Set<String>()
            let opts = machineOrder.compactMap { envID -> NewTaskEnvironmentOption? in
                guard let rec = pairedMachines[envID] else { return nil }
                seen.insert(envID); seen.insert(rec.nodeID)
                let phase = Self.composerPhase(for: connectionStatusByEnv[envID] ?? .offline)
                let label = frames.hostLabel(for: envID) ?? rec.displayName
                return NewTaskEnvironmentOption(id: envID, label: label, kind: Self.environmentKind(for: label), phase: phase, canOperate: phase == .connected, canWriteSourceControl: phase == .connected)
            }
            return (opts, seen)
        }
        let connected = lock.withLock { Set(socketIDByEnv.keys) }
        let peers = frames.catalog.liveFleetPeers(connectedTransports: connected).compactMap { p -> NewTaskEnvironmentOption? in
            guard !p.isHidden, p.isEnabled, !seenIDs.contains(p.nodeID) else { return nil }
            let st = p.state.lowercased()
            let phase: ComposerConnectionPhase = !connected.contains(p.transportEnvironmentID) ? .offline : (p.isOnline || st == "online" || st == "connected") ? .connected : (["connecting", "reconnecting", "starting", "waking"].contains(st) ? .connecting : .offline)
            return NewTaskEnvironmentOption(id: p.nodeID, label: p.label, kind: Self.environmentKind(for: p.label), phase: phase, canOperate: phase == .connected, canWriteSourceControl: phase == .connected)
        }
        var envs = pairedEnvs + peers
        let defaultID = await defaultNewTaskEnvironmentID(among: envs)
        for index in envs.indices { envs[index].isDefault = envs[index].id == defaultID }
        return NewTaskContextSnapshot(environments: envs, projects: frames.catalog.liveProjects().map(Self.projectOption), modelsByEnvironment: frames.catalog.liveModelsByEnvironment(), supportsAttachmentImport: envs.contains(where: \.isConnected), maxAttachments: 10, isAwaitingMachines: isAwaitingFirstMachineAnswer)
    }

    /// The machine New thread opens on: the "Default machine" setting, read from the computer Settings saves it on (RN
    /// useExecutionMachine.ts:88-93). An unknown or removed machine, and a last used one that is offline, leave the
    /// active machine.
    private func defaultNewTaskEnvironmentID(among options: [NewTaskEnvironmentOption]) async -> String? {
        let (paired, online) = lock.withLock { () -> ([String], [String]) in
            let paired = machineOrder.filter { pairedMachines[$0] != nil }
            return (paired, paired.filter { connectionStatusByEnv[$0] == .online })
        }
        let primary = executionPrimaryID
        let settings = (online.first ?? paired.first).map { frames.botSettings.snapshot(for: $0) }
        let choice = TerminalLauncherLogic.parseDefaultExecutionMachine(settings?.defaultExecutionMachineSetting) ?? .last
        let wanted: String? = switch choice {
        case .last: await LastExecutionMachineStore.shared.lastMachine(primary: primary)
        case .hub: settings?.fleetHomeNodeID
        case .machine(let nodeID): nodeID
        }
        guard let wanted, let match = options.first(where: { $0.id == wanted })
            ?? options.first(where: { option in
                lock.withLock { pairedMachines[option.id]?.nodeID } == wanted || frames.catalog.localNodeID(forTransport: option.id) == wanted
            }) else { return primary }
        return choice == .last && !match.isConnected ? primary : match.id
    }

    /// The machine the last used one is remembered under, shared with the New terminal sheet.
    private var executionPrimaryID: String? { lock.withLock { activeMachineID ?? machineOrder.first } }

    private func rememberExecutionMachine(_ environmentID: String) async {
        await LastExecutionMachineStore.shared.remember(primary: executionPrimaryID, environmentId: environmentID)
    }

    /// Launch is not over: the saved machines are not read yet, none of them was dialed yet, or a connected one did not send
    /// its projects yet. Machines that are only offline do not count, and neither do fleet peers, which send no projects
    /// until they are opened.
    private var isAwaitingFirstMachineAnswer: Bool {
        if hasPendingHydrationRetry { return true }
        let disabled = machineStore.currentOverrides().disabledEnvironmentIDs
        let (isUndialed, connected) = lock.withLock { () -> (Bool, [String]) in
            let usable = machineOrder.filter { pairedMachines[$0] != nil && !revokedEnvIDs.contains($0) && !disabled.contains($0) }
            // The app dials one machine at launch and marks all of them offline before that.
            let isDialed = usable.contains { (socketGenerationByEnv[$0] ?? 0) > 0 || socketIDByEnv[$0] != nil }
            return (!usable.isEmpty && !isDialed, usable.filter { socketIDByEnv[$0] != nil })
        }
        return isUndialed || connected.contains { !frames.catalog.hasProjectList(environmentID: $0) }
    }

    public func openScratchLocation(environmentId: String) async throws -> NewTaskStartLocation {
        let envID = try requireExplicitEnvironmentID(environmentId)
        guard lock.withLock({ pairedMachines[envID] != nil }) || frames.catalog.fleetPeer(nodeID: envID, connectedTransports: lock.withLock { Set(socketIDByEnv.keys) }) != nil else {
            throw GoatCoreError.environmentOffline(environmentID: envID)
        }
        if let s = frames.catalog.liveProjects(environmentID: envID).first(where: \.isScratch) {
            return NewTaskStartLocation(environmentId: envID, projectId: s.id, cwd: s.workspaceRoot.isEmpty ? "~" : s.workspaceRoot)
        }
        return NewTaskStartLocation(environmentId: envID, projectId: newTaskNoProjectStartLocationID, cwd: "~")
    }

    public func loadNewTaskBranches(environmentId: String, cwd: String, query: String, refKind: NewTaskRefKind, cursor: Int?, refresh: Bool) async throws -> NewTaskBranchPage {
        let (transportEnvID, remote) = try resolveNewTaskTransport(for: environmentId)
        var params: [String: Any] = ["cwd": cwd, "refKind": refKind.rawValue, "refresh": refresh]
        if let q = query.trimmedNonEmpty { params["query"] = q }; if let cursor, cursor >= 0 { params["cursor"] = cursor }
        if let remote { params["machine"] = remote.wireObject }
        return Self.parseBranchPage(from: try await performCanonicalRPC(environmentID: transportEnvID, method: "list_refs", paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params), clientRequestID: UUID().uuidString))
    }

    public func switchNewTaskBranch(environmentId: String, cwd: String, refName: String) async throws -> String? {
        let (transportEnvID, remote) = try resolveNewTaskTransport(for: environmentId)
        var params: [String: Any] = ["cwd": cwd, "branch": refName]; if let remote { params["machine"] = remote.wireObject }
        let raw = try await performCanonicalRPC(environmentID: transportEnvID, method: "git_checkout_branch", paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params), clientRequestID: UUID().uuidString)
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(raw) else { return nil }
        return (((root["gitCheckoutBranch"] as? [String: Any]) ?? root)["branch"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    public func enqueueNewThread(_ request: NewTaskEnqueueRequest) async throws -> GoatThreadRef {
        if let existing = try await newThreadEnqueueStatus(messageId: request.messageId) { return existing }
        let envID = try requireExplicitEnvironmentID(request.environmentId)
        let isOnline = lock.withLock { socketIDByEnv[envID] != nil }
        let normalized = Self.normalizeNewTaskDraft(NewTaskDraftNormalizationRequest(draftID: request.threadId, text: request.text, attachmentIDs: request.attachments.map(\.id)))
        var uploaded: [NewTaskUploadedAttachment] = []
        if isOnline {
            for item in request.attachments { uploaded.append(try await uploadDraftAttachment(transportEnvironmentId: envID, attachment: item, progress: { _ in })) }
        } else if !request.attachments.isEmpty { throw GoatCoreError.environmentOffline(environmentID: envID) }

        let payloadJSON = LiveGoatCoreClientProjections.encodeJSON(try buildStartThreadParams(
            environmentID: envID, transportEnvironmentID: envID, remoteMachine: nil, projectId: request.projectId, cwd: request.cwd,
            workspace: request.workspace, configuration: request.configuration, text: normalized.trimmedText, uploadedAttachments: uploaded
        ))
        let resolvedTID: String
        if isOnline {
            resolvedTID = Self.extractThreadID(from: try await performCanonicalRPC(environmentID: envID, method: "start_thread", paramsJSON: payloadJSON, clientRequestID: request.commandId)) ?? request.threadId
        } else {
            _ = try bridge.enqueueOutbox(entryID: Self.newThreadOutboxEntryID(messageId: request.messageId), clientRequestID: request.commandId, environmentID: envID, scopeID: request.threadId, kind: .threadMessage, payloadJSON: payloadJSON, attachmentPaths: [])
            invalidateOutboxEmptyCache(for: envID); resolvedTID = request.threadId
        }
        let ref = GoatThreadRef(environmentId: envID, threadId: resolvedTID)
        cacheStartedThread(ref: ref, messageID: request.messageId, configuration: request.configuration)
        if isOnline { await rememberExecutionMachine(envID) } else { notifyPendingOutboxChanged() }
        notifyWorkspaceChanged()
        return ref
    }

    public func newThreadEnqueueStatus(messageId: String) async throws -> GoatThreadRef? {
        if let cached = lock.withLock({ newThreadEnqueuedByMessageID[messageId] }) { return cached }
        guard let m = try newThreadOutboxRecord(entryID: Self.newThreadOutboxEntryID(messageId: messageId)) else { return nil }
        let ref = GoatThreadRef(environmentId: m.environmentID, threadId: m.scopeID)
        lock.withLock { newThreadEnqueuedByMessageID[messageId] = ref }; return ref
    }

    func newThreadOutboxRecord(entryID: String) throws -> NativeOutboxEntryRecord? {
        for envID in lock.withLock({ machineOrder }) {
            if let m = try bridge.listOutbox(environmentID: envID, scopeID: "").first(where: { $0.environmentID == envID && $0.kind == .threadMessage && $0.entryID == entryID }) { return m }
        }
        return nil
    }

    public var projectsManagerClient: (any ProjectsManagerClient)? { LiveProjectsManagerClient(client: self) }

    public func fleetTarget(environmentId: String) -> NewTaskFleetTarget? {
        guard let id = environmentId.trimmedNonEmpty,
              let p = frames.catalog.fleetPeer(nodeID: id, connectedTransports: lock.withLock { Set(socketIDByEnv.keys) }) else { return nil }
        return NewTaskFleetTarget(environmentId: p.nodeID, machineLabel: p.label, transportEnvironmentId: p.transportEnvironmentID)
    }

    public func openFleetMachine(environmentId: String) async throws -> [NewTaskProjectOption] {
        let envID = try requireExplicitEnvironmentID(environmentId)
        if lock.withLock({ pairedMachines[envID] != nil }) { return frames.catalog.liveProjects(environmentID: envID).filter { !$0.isArchived }.map(Self.projectOption) }
        guard let peer = frames.catalog.fleetPeer(nodeID: envID, connectedTransports: lock.withLock { Set(socketIDByEnv.keys) }) else { throw GoatCoreError.environmentOffline(environmentID: envID) }
        let remote = RemoteMachineWireTarget(nodeID: peer.nodeID, name: peer.label)
        try? sendFireAndForgetFrame(environmentID: peer.transportEnvironmentID, frameJSON: LiveGoatCoreClientProjections.encodeJSON(["type": "set_machine_interest", "reqId": UUID().uuidString, "clientRequestId": UUID().uuidString, "machine": remote.wireObject, "level": "focus"]))
        let raw = try await performCanonicalRPC(environmentID: peer.transportEnvironmentID, method: "get_machine_new_thread_options", paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["machine": remote.wireObject]), clientRequestID: UUID().uuidString, timeoutMs: 10_000)
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(raw) else { return [] }
        let val = (root["value"] as? [String: Any]) ?? root
        let opts = (val["machineNewThreadOptions"] as? [String: Any]) ?? (root["machineNewThreadOptions"] as? [String: Any]) ?? val
        let wtIDs = Set((opts["worktreeProjectIds"] as? [String]) ?? [])
        let details: [LiveProjectDetail] = ((opts["projects"] as? [[String: Any]]) ?? []).compactMap { o in
            guard let id = (o["id"] as? String)?.trimmedNonEmpty, (o["archivedAt"] as? String)?.trimmedNonEmpty == nil, (o["archived"] as? Bool) != true else { return nil }
            let path = ((o["workspaceRoot"] as? String) ?? (o["root"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            let title = ((o["title"] as? String) ?? (o["name"] as? String))?.trimmedNonEmpty ?? (path.isEmpty ? id : URL(fileURLWithPath: path).lastPathComponent)
            return LiveProjectDetail(
                id: id, environmentID: peer.nodeID, title: title, workspaceRoot: path,
                repositoryIdentity: (((o["repositoryIdentity"] as? [String: Any])?["canonicalKey"] as? String) ?? (o["repositoryIdentity"] as? String))?.trimmedNonEmpty,
                isPinned: (o["pinnedAt"] as? String)?.trimmedNonEmpty != nil || (o["pinned"] as? Bool) == true, isArchived: false,
                isScratch: (o["isScratch"] as? Bool) ?? (id == newTaskNoProjectStartLocationID), isGitRepository: wtIDs.contains(id) || ((o["isGitRepository"] as? Bool) ?? false),
                defaultModelID: ((o["defaultModelSelection"] as? [String: Any])?["model"] as? String)?.trimmedNonEmpty, threadEnvMode: (o["defaultThreadEnvMode"] as? String).flatMap(ProjectThreadEnvMode.init(rawValue:)) ?? .inherit, submoduleMode: .inherit
            )
        }
        frames.catalog.recordOpenedFleetProjects(details, forNodeID: peer.nodeID)
        if let providers = opts["providers"] as? [[String: Any]], !providers.isEmpty {
            let p: [String: Any] = ["providers": providers, "machine": remote.wireObject]
            frames.catalog.updateProviders(from: p, environmentID: peer.transportEnvironmentID); _ = frames.threadList.updateProviders(from: p, environmentID: peer.transportEnvironmentID)
        }
        notifyWorkspaceChanged(); return details.map(Self.projectOption)
    }

    public func deleteAttachmentUpload(transportEnvironmentId: String, attachmentId: String) async throws {
        let trimmedAttachmentID = attachmentId.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedAttachmentID.isEmpty else { return }
        let envID = try requireExplicitEnvironmentID(transportEnvironmentId)
        do {
            _ = try await performCanonicalRPCWithStructuredError(
                environmentID: envID,
                method: "delete_attachment_upload",
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["attachmentId": trimmedAttachmentID]),
                clientRequestID: UUID().uuidString
            )
        } catch let err as LiveStructuredRPCError {
            let reason = err.reason.lowercased()
            let message = err.message.lowercased()
            if reason == "attachment_not_found" || reason == "not_found"
                || message.contains("attachment_not_found") || message.contains("not_found") {
                return
            }
            throw GoatCoreError.rpcFailure(message: err.message)
        }
    }

    public func startFleetThread(_ request: NewTaskFleetStartRequest) async throws -> GoatThreadRef {
        let transportEnvID = try requireExplicitEnvironmentID(request.transportEnvironmentId), remoteNodeID = try requireExplicitEnvironmentID(request.environmentId)
        let remoteLabel = frames.catalog.fleetPeer(nodeID: remoteNodeID, connectedTransports: lock.withLock { Set(socketIDByEnv.keys) })?.label ?? request.machineLabel.trimmedNonEmpty ?? remoteNodeID
        let remote = RemoteMachineWireTarget(nodeID: remoteNodeID, name: remoteLabel)
        let normalized = Self.normalizeNewTaskDraft(NewTaskDraftNormalizationRequest(draftID: request.threadId, text: request.text, attachmentIDs: request.uploadedAttachments.map(\.id)))
        let params = try buildStartThreadParams(environmentID: remoteNodeID, transportEnvironmentID: transportEnvID, remoteMachine: remote, projectId: request.projectId, cwd: request.cwd, workspace: request.workspace, configuration: request.configuration, text: normalized.trimmedText, uploadedAttachments: request.uploadedAttachments)
        do {
            let rpcJSON = try await performCanonicalRPCWithStructuredError(environmentID: transportEnvID, method: "start_thread", paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params), clientRequestID: request.commandId)
            let resolvedID = Self.extractThreadID(from: rpcJSON) ?? request.threadId
            let ref = GoatThreadRef(environmentId: remoteNodeID, threadId: resolvedID)
            frames.seedProvisionalLifecycle(LiveThreadCardLifecycleRecord(
                transportEnvironmentID: transportEnvID, rawThreadID: resolvedID, appliedSeq: 0, settled: false, snoozedUntil: nil, snoozedAtMs: nil, wokeAt: nil, wokeAtMs: nil,
                unread: false, openAsks: 0, isWorking: true, isWaiting: false, needsInput: false, hasOpenApprovalOrOtherRequest: false, hasChildAttention: false, isQueuedOnHost: false,
                needsYouAtMs: nil, latestFailedAtMs: nil, latestUserMessageAtMs: nil, latestRunCompletedAtMs: nil, updatedAtMs: Int64(Date().timeIntervalSince1970 * 1000.0),
                branch: request.workspace.branch?.name, remoteMachineNodeID: remoteNodeID, remoteMachineName: remoteLabel, autoSettleDisabled: false,
                providerInstanceID: frames.catalog.providerInstanceID(forModelID: request.configuration.modelID, environmentID: remoteNodeID)
            ), forScopedID: HostScopedThreadID.format(environmentID: remoteNodeID, threadID: resolvedID))
            cacheStartedThread(ref: ref, messageID: nil, configuration: request.configuration)
            await rememberExecutionMachine(remoteNodeID)
            notifyWorkspaceChanged(); return ref
        } catch let err as LiveStructuredRPCError {
            let s = "\(err.reason) \(err.message)".lowercased()
            if s.contains("unknown_outcome") || s.contains("no_answer") || s.contains("timeout") || s.contains("timed out") { throw NewTaskFleetStartError.unknownOutcome(err.message) }
            throw NewTaskFleetStartError.refused(err.message)
        } catch let err as GoatCoreError {
            if case .environmentOffline = err { throw NewTaskFleetStartError.unknownOutcome(err.localizedDescription) }
            if case .rpcFailure(let m) = err {
                let l = m.lowercased()
                if l.contains("timed out") || l.contains("unknown_outcome") || l.contains("no_answer") { throw NewTaskFleetStartError.unknownOutcome(m) }
                throw NewTaskFleetStartError.refused(m)
            }
            throw NewTaskFleetStartError.refused(err.localizedDescription)
        } catch { throw NewTaskFleetStartError.unknownOutcome(error.localizedDescription) }
    }

    func requireExplicitEnvironmentID(_ explicit: String) throws -> String {
        guard let trimmed = explicit.trimmedNonEmpty else { throw GoatCoreError.environmentOffline(environmentID: "") }
        return trimmed
    }

    func resolveNewTaskTransport(for environmentID: String) throws -> (transportEnvironmentID: String, remoteMachine: RemoteMachineWireTarget?) {
        let envID = try requireExplicitEnvironmentID(environmentID)
        let (isPaired, connected) = lock.withLock { (pairedMachines[envID] != nil, Set(socketIDByEnv.keys)) }
        if isPaired { return (envID, nil) }
        if let p = frames.catalog.fleetPeer(nodeID: envID, connectedTransports: connected) { return (p.transportEnvironmentID, RemoteMachineWireTarget(nodeID: p.nodeID, name: p.label)) }
        throw GoatCoreError.environmentOffline(environmentID: envID)
    }

    private func cacheStartedThread(ref: GoatThreadRef, messageID: String?, configuration: ComposerConfiguration) {
        let scoped = HostScopedThreadID.format(environmentID: ref.environmentId, threadID: ref.threadId)
        let enriched = LiveThreadEngineConfig.enrichLabel(for: configuration, availableModels: frames.catalog.liveModelsByEnvironment()[ref.environmentId]?.models ?? [])
        lock.withLock { if let messageID { newThreadEnqueuedByMessageID[messageID] = ref }; composerConfigByScopedThread[scoped] = enriched }
        frames.catalog.setComposerConfigBaseline(nil, forScopedThread: scoped)
    }

    /// Applies canonical `ComposerContextRecord` extraction (`thread`, `app`) and `<goat_context version="1">`
    /// capability serialization (`@Computer`, `@Browser`, `@Phone`) to `start_thread` params.
    public static func applyStartThreadContextWire(
        to params: inout [String: Any],
        text: String,
        remoteMachineForThread: (String) -> ComposerContextWireMachine?
    ) {
        let prepared = ComposerContextWireSerializer.prepareForSend(
            text: text,
            remoteMachineForThread: remoteMachineForThread
        )
        let trimmedText = prepared.text.trimmingCharacters(in: .whitespacesAndNewlines)
        if !trimmedText.isEmpty {
            params["text"] = trimmedText
        }
        let records = prepared.contextRecords
        if !records.isEmpty {
            params["contextRecords"] = records
        }
    }

    private func remoteMachineForMentionedThread(
        rawThreadID: String,
        targetEnvironmentID: String
    ) -> ComposerContextWireMachine? {
        for (_, card) in frames.threadList.allLifecycleRecords() where card.rawThreadID == rawThreadID {
            let transportLabel = frames.hostLabel(for: card.transportEnvironmentID)
                ?? lock.withLock { pairedMachines[card.transportEnvironmentID]?.displayName }
            if let resolved = ComposerContextWireSerializer.resolveRemoteMachine(
                remoteMachineNodeID: card.remoteMachineNodeID,
                remoteMachineName: card.remoteMachineName,
                transportEnvironmentID: card.transportEnvironmentID,
                transportLabel: transportLabel,
                targetEnvironmentID: targetEnvironmentID
            ) {
                return resolved
            }
        }
        return nil
    }

    /// A new thread's message is queued the way the host gets it, so an edited one is prepared again. Keeps the records the
    /// text still refers to; its links to threads give theirs again.
    func editedStartThreadPayload(_ payload: [String: Any], text: String, environmentID: String) -> [String: Any] {
        var edited = payload
        edited["contextRecords"] = nil
        let node = (payload["machine"] as? [String: Any])?["nodeId"] as? String ?? environmentID
        Self.applyStartThreadContextWire(
            to: &edited, text: text,
            remoteMachineForThread: { self.remoteMachineForMentionedThread(rawThreadID: $0, targetEnvironmentID: node) }
        )
        let wireText = edited["text"] as? String ?? ""
        let kept = (payload["contextRecords"] as? [[String: Any]] ?? []).filter { record in
            guard record["threadId"] == nil else { return false }
            guard let bundleID = record["appBundleId"] as? String, let mention = record["mentionId"] as? String else { return true }
            return wireText.contains("](\(ComposerContextWireSerializer.appLinkTarget(bundleID)))") || wireText.contains("; ref=\(mention)]")
        }
        let keptMentions = Set(kept.compactMap { $0["mentionId"] as? String })
        let added = (edited["contextRecords"] as? [[String: Any]] ?? []).filter { !keptMentions.contains($0["mentionId"] as? String ?? "") }
        edited["contextRecords"] = kept.isEmpty && added.isEmpty ? nil : kept + added
        // The thread is named after what it starts with, by the rule `buildStartThreadParams` uses.
        let files = (payload["attachments"] as? [[String: Any]] ?? []).map {
            LiveThreadTitleSeed.AttachmentInput(type: $0["type"] as? String ?? "file", name: $0["name"] as? String ?? "")
        }
        edited["title"] = LiveThreadTitleSeed.derive(text: ComposerContextWireSerializer.plainTextForTitleSeed(text), attachments: files)
        return edited
    }

    private func buildStartThreadParams(
        environmentID: String, transportEnvironmentID: String, remoteMachine: RemoteMachineWireTarget?, projectId: String, cwd: String?,
        workspace: NewTaskWorkspaceSelection, configuration: ComposerConfiguration, text: String, uploadedAttachments: [NewTaskUploadedAttachment]
    ) throws -> [String: Any] {
        var params: [String: Any] = ["kind": "user", "runtimeMode": configuration.runtimeMode.rawValue, "interactionMode": configuration.interactionMode.rawValue]
        let targetEnvID = remoteMachine?.nodeID ?? environmentID
        Self.applyStartThreadContextWire(
            to: &params,
            text: text,
            remoteMachineForThread: { rawThreadID in
                self.remoteMachineForMentionedThread(rawThreadID: rawThreadID, targetEnvironmentID: targetEnvID)
            }
        )
        let titleSeedText = ComposerContextWireSerializer.plainTextForTitleSeed(text)
        params["title"] = LiveThreadTitleSeed.derive(text: titleSeedText, attachments: uploadedAttachments.map { att in
            let meta = cachedUploadedAttachmentMetadata(environmentID: att.transportEnvironmentId.isEmpty ? transportEnvironmentID : att.transportEnvironmentId, uploadedAttachmentID: att.uploadedAttachmentId)
            return LiveThreadTitleSeed.AttachmentInput(type: meta?.type ?? (att.mimeType.lowercased().hasPrefix("image/") ? "image" : "file"), name: meta?.name ?? att.fileName)
        })
        if let remoteMachine { params["machine"] = remoteMachine.wireObject }
        if !projectId.isEmpty && projectId != newTaskNoProjectStartLocationID { params["projectId"] = projectId }
        if let resolvedCwd = (workspace.worktreePath ?? cwd)?.trimmedNonEmpty { params["cwd"] = resolvedCwd }
        if !configuration.modelID.isEmpty, configuration.modelID != "default" {
            var sel: [String: Any] = ["instanceId": frames.catalog.providerInstanceID(forModelID: configuration.modelID, environmentID: remoteMachine?.nodeID ?? environmentID) ?? "default", "model": configuration.modelID]
            if !configuration.optionSelections.isEmpty {
                sel["options"] = configuration.optionSelections.map { opt -> [String: Any] in ["id": opt.id, "value": { switch opt.value { case .string(let s): s as Any; case .bool(let b): b as Any } }()] }
            }
            params["modelSelection"] = sel
        }
        if let wtPath = workspace.worktreePath?.trimmedNonEmpty {
            var s: [String: Any] = ["type": "existing_worktree", "worktreePath": wtPath]; if let b = workspace.branch?.name.trimmedNonEmpty { s["branch"] = b }; params["workspaceStrategy"] = s
        } else if workspace.mode == .local {
            var s: [String: Any] = ["type": "root"]; if remoteMachine == nil, let b = workspace.branch?.name.trimmedNonEmpty { s["branch"] = b }; params["workspaceStrategy"] = s
        } else {
            // Always sent: the host starts from the remote when it is missing (`START_FROM_ORIGIN_DEFAULT`, prepare.rs:45).
            var s: [String: Any] = ["type": "worktree", "startFromOrigin": workspace.startFromOrigin]; if let b = workspace.branch?.name.trimmedNonEmpty { s["baseRef"] = b }; params["workspaceStrategy"] = s
        }
        if !uploadedAttachments.isEmpty {
            params["attachments"] = try uploadedAttachments.map { att -> [String: Any] in
                guard let meta = cachedUploadedAttachmentMetadata(environmentID: att.transportEnvironmentId.isEmpty ? transportEnvironmentID : att.transportEnvironmentId, uploadedAttachmentID: att.uploadedAttachmentId) else {
                    throw GoatCoreError.rpcFailure(message: "Upload metadata for '\(att.fileName)' is missing; attach it again.")
                }
                return meta.wireDictionary()
            }
        }
        return params
    }

    static func newThreadOutboxEntryID(messageId: String) -> String { "new-thread-\(messageId)" }
    private static func projectOption(_ p: LiveProjectDetail) -> NewTaskProjectOption {
        let mode: NewTaskWorkspaceMode? = switch p.threadEnvMode { case .worktree: .worktree; case .local: .local; case .inherit: nil }
        return NewTaskProjectOption(id: p.id, environmentId: p.environmentID, title: p.title, workspaceRoot: p.workspaceRoot, isGitRepository: p.isGitRepository, repositoryIdentity: p.repositoryIdentity, isPinned: p.isPinned, isScratch: p.isScratch, isArchived: p.isArchived, cloneState: .none, defaultModelID: p.defaultModelID, defaultWorkspaceMode: mode)
    }
    private static func extractThreadID(from rawJSON: String?) -> String? {
        guard let r = LiveGoatCoreClientProjections.parseJSONObject(rawJSON) else { return nil }
        return (r["threadId"] as? String)?.trimmedNonEmpty ?? ((r["thread"] as? [String: Any])?["id"] as? String)?.trimmedNonEmpty ?? (r["id"] as? String)?.trimmedNonEmpty
    }
    private static func parseBranchPage(from rawJSON: String?) -> NewTaskBranchPage {
        guard let r = LiveGoatCoreClientProjections.parseJSONObject(rawJSON) else { return NewTaskBranchPage(refs: [], nextCursor: nil, isAtRepositoryRoot: nil) }
        let c = (r["listRefs"] as? [String: Any]) ?? r
        let refs: [NewTaskBranchRef] = ((c["refs"] as? [[String: Any]]) ?? []).compactMap { o in
            guard let name = (o["name"] as? String)?.trimmedNonEmpty else { return nil }
            return NewTaskBranchRef(name: name, isRemote: (o["isRemote"] as? Bool) ?? false, remoteName: o["remoteName"] as? String, upstreamRef: o["upstreamRef"] as? String, current: (o["current"] as? Bool) ?? false, worktreePath: o["worktreePath"] as? String, isDefault: (o["isDefault"] as? Bool) ?? false)
        }
        return NewTaskBranchPage(refs: refs, nextCursor: (c["nextCursor"] as? Int) ?? (c["nextCursor"] as? NSNumber)?.intValue, isAtRepositoryRoot: c["isAtRepositoryRoot"] as? Bool)
    }
    private static func composerPhase(for status: MachineConnectionStatus) -> ComposerConnectionPhase {
        switch status { case .online: .connected; case .connecting: .connecting; case .degraded: .reconnecting; case .offline: .offline; case .authExpired: .refused }
    }
    private static func environmentKind(for label: String) -> NewTaskEnvironmentOption.Kind {
        let l = label.lowercased()
        return (l.contains("book") || l.contains("mbp") || l.contains("laptop")) ? .laptop : (l.contains("linux") || l.contains("server") || l.contains("oracle")) ? .server : l.contains("cloud") ? .cloud : .desktop
    }
}

extension LiveGoatCoreClient: NewTaskMentionAppsClientProtocol {
    public func listNewTaskDesktopAppsListing(environmentID: String) async throws -> NewTaskDesktopAppsListing {
        let (transportEnvID, remote) = try resolveNewTaskTransport(for: environmentID)
        // `list_desktop_apps` is a closed local frame without a `machine` field.
        guard remote == nil else { return NewTaskDesktopAppsListing(apps: []) }
        let raw = try await performCanonicalRPC(
            environmentID: transportEnvID,
            method: "list_desktop_apps",
            paramsJSON: "{}",
            clientRequestID: UUID().uuidString
        )
        return Self.parseDesktopAppsListing(from: raw)
    }

    public static func parseDesktopAppsListing(from rawJSON: String?) -> NewTaskDesktopAppsListing {
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(rawJSON) else {
            return NewTaskDesktopAppsListing(apps: [])
        }
        let container = (root["desktopApps"] as? [String: Any]) ?? root
        let entries = (container["apps"] as? [[String: Any]]) ?? []
        let enabled = (container["computerUseEnabled"] as? Bool) ?? true
        let rawUnavailable = (container["unavailableReason"] as? String)?.trimmedNonEmpty
        let unavailableReason: String? = {
            if !enabled { return "Computer Use is turned off on this computer." }
            guard let rawUnavailable else { return nil }
            switch rawUnavailable {
            case "computer_use_disabled", "disabled":
                return "Computer Use is turned off on this computer."
            case "unsupported_platform":
                return "Computer Use is not supported on this computer."
            case "permissions_needed", "missing_permission":
                return "Grant Screen Recording and Accessibility permissions on this computer."
            case "helper_unavailable":
                return "Computer Use helper is unavailable on this computer."
            default:
                return "Computer Use is unavailable on this computer."
            }
        }()
        let apps: [NewTaskMentionApp] = entries.compactMap { item in
            guard let id = (item["id"] as? String)?.trimmedNonEmpty else { return nil }
            let name = (item["name"] as? String)?.trimmedNonEmpty ?? id
            let aliases = ((item["aliases"] as? [String]) ?? []).compactMap(\.trimmedNonEmpty)
            return NewTaskMentionApp(bundleID: id, name: name, aliases: aliases)
        }
        return NewTaskDesktopAppsListing(
            apps: apps,
            computerUseEnabled: enabled,
            unavailableReason: unavailableReason
        )
    }
}

extension CutoverGatedGoatCoreClient: NewTaskMentionAppsClientProtocol {
    public func listNewTaskDesktopAppsListing(environmentID: String) async throws -> NewTaskDesktopAppsListing {
        try await gated("loading desktop apps") { underlying in
            guard let provider = underlying as? any NewTaskMentionAppsClientProtocol else {
                return NewTaskDesktopAppsListing(apps: [])
            }
            return try await provider.listNewTaskDesktopAppsListing(environmentID: environmentID)
        }
    }
}

extension DeferredLiveGoatCoreClient: NewTaskMentionAppsClientProtocol {
    func listNewTaskDesktopAppsListing(environmentID: String) async throws -> NewTaskDesktopAppsListing {
        guard let provider = resolveForPenPairing() as? any NewTaskMentionAppsClientProtocol else {
            return NewTaskDesktopAppsListing(apps: [])
        }
        return try await provider.listNewTaskDesktopAppsListing(environmentID: environmentID)
    }
}
