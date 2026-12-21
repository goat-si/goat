import Foundation

/// Paths 3, 4, and 5 on `LiveGoatCoreClient`:
/// - Path 3: Thread feed (`subscribe_thread` + `read_page` with `before` & `lines` + active Markdown tail)
/// - Path 4: Message send (Rust send-first outbox + `send_input` `InputMode` + `cancel_queued` `inputId`)
/// - Path 5: Priority Inbox approvals & questions (`resolve_request` `outcome` + offline approval outbox + RFC3339 snooze)
extension LiveGoatCoreClient {
    // MARK: - Path 5: Priority Inbox

    private func resolveOfflineApprovalOutboxTarget(
        for target: InboxRPCTarget
    ) -> (environmentID: String, machineWire: [String: Any]?) {
        let scoped = HostScopedThreadID.format(environmentID: target.environmentID, threadID: target.rawThreadID)
        if let rec = frames.threadList.lifecycleRecord(forScopedID: scoped),
           let remoteNode = rec.remoteMachineNodeID,
           !remoteNode.isEmpty {
            let name = (rec.remoteMachineName?.trimmingCharacters(in: .whitespacesAndNewlines))
                .flatMap { $0.isEmpty ? nil : $0 } ?? remoteNode
            return (
                environmentID: rec.transportEnvironmentID,
                machineWire: target.remoteMachineWire ?? ["nodeId": remoteNode, "name": name]
            )
        }
        let isDirectlyPaired = lock.withLock { pairedMachines[target.environmentID] != nil }
        if !isDirectlyPaired, let peer = frames.catalog.fleetPeer(nodeID: target.environmentID) {
            let name = peer.label.trimmingCharacters(in: .whitespacesAndNewlines)
            return (
                environmentID: peer.transportEnvironmentID,
                machineWire: target.remoteMachineWire ?? ["nodeId": peer.nodeID, "name": name.isEmpty ? peer.nodeID : name]
            )
        }
        return (environmentID: target.environmentID, machineWire: target.remoteMachineWire)
    }

    public func resolveDecision(decisionID: String, action: InboxDecisionAction) async throws {
        let target = try resolveInboxRPCTarget(decisionID: decisionID)
        let outcome = action.providerDecision.rawValue
        let clientRequestID = UUID().uuidString
        var payload: [String: Any] = [
            "threadId": target.rawThreadID,
            "requestId": target.requestID,
            "outcome": outcome,
        ]
        if let machine = target.remoteMachineWire { payload["machine"] = machine }
        let paramsJSON = LiveGoatCoreClientProjections.encodeJSON(payload)
        let resolvedRoute = try? resolveCanonicalRPCRoute(environmentID: target.environmentID, method: "resolve_request", paramsJSON: paramsJSON)
        if resolvedRoute == nil {
            let offlineTarget = resolveOfflineApprovalOutboxTarget(for: target)
            if payload["machine"] == nil, let machine = offlineTarget.machineWire {
                payload["machine"] = machine
            }
            let outboxPayloadJSON = LiveGoatCoreClientProjections.encodeJSON(payload)
            _ = try bridge.enqueueOutbox(
                entryID: "approval-\(target.requestID)-\(clientRequestID)",
                clientRequestID: clientRequestID,
                environmentID: offlineTarget.environmentID,
                scopeID: target.rawThreadID,
                kind: .offlineApproval,
                payloadJSON: outboxPayloadJSON,
                attachmentPaths: []
            )
            return
        }
        _ = try await performCanonicalRPC(
            environmentID: target.environmentID,
            method: "resolve_request",
            paramsJSON: paramsJSON,
            clientRequestID: clientRequestID
        )
    }

    public func answerDecision(decisionID: String, answer: String) async throws {
        let trimmed = answer.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Enter an answer before submitting.")
        }
        let target = try resolveInboxRPCTarget(decisionID: decisionID)
        let meta = target.meta
        let matchedOption = meta?.options.first(where: {
            $0.id.caseInsensitiveCompare(trimmed) == .orderedSame
                || $0.label.caseInsensitiveCompare(trimmed) == .orderedSame
        })?.id
        var payload: [String: Any] = [
            "threadId": target.rawThreadID,
            "requestId": target.requestID,
        ]
        if let machine = target.remoteMachineWire { payload["machine"] = machine }
        if meta?.requestKind == "resend" {
            let lower = (matchedOption ?? trimmed).lowercased()
            switch lower {
            case "resend": payload["outcome"] = "resend"
            case "dropped", "drop": payload["outcome"] = "dropped"
            default:
                throw GoatCoreError.rpcFailure(message: "Resend answer requires 'resend' or 'dropped'.")
            }
        } else if meta?.source == "decision", let matchedOption {
            payload["text"] = trimmed
            payload["outcome"] = "decided"
            payload["optionId"] = matchedOption
        } else {
            payload["text"] = trimmed
            payload["outcome"] = "answered"
            if let qID = meta?.firstQuestionID, !qID.isEmpty {
                payload["answers"] = [qID: trimmed]
            }
        }
        let paramsJSON = LiveGoatCoreClientProjections.encodeJSON(payload)
        _ = try await performCanonicalRPC(
            environmentID: target.environmentID,
            method: "resolve_request",
            paramsJSON: paramsJSON,
            clientRequestID: UUID().uuidString
        )
    }

    public func answerDecision(decisionID: String, answers: [String: ThreadUserInputAnswer]) async throws {
        guard !answers.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Enter an answer before submitting.")
        }
        let target = try resolveInboxRPCTarget(decisionID: decisionID)
        var payload: [String: Any] = [
            "threadId": target.rawThreadID,
            "requestId": target.requestID,
        ]
        if let machine = target.remoteMachineWire { payload["machine"] = machine }
        try Self.populateAnswerRequestPayload(&payload, answers: answers, metaOptions: target.meta?.options)
        let paramsJSON = LiveGoatCoreClientProjections.encodeJSON(payload)
        _ = try await performCanonicalRPC(
            environmentID: target.environmentID,
            method: "resolve_request",
            paramsJSON: paramsJSON,
            clientRequestID: UUID().uuidString
        )
    }

    static func populateAnswerRequestPayload(
        _ payload: inout [String: Any],
        answers: [String: ThreadUserInputAnswer],
        metaOptions: [(id: String, label: String)]?
    ) throws {
        if answers.count == 1, let (questionID, value) = answers.first, questionID == "goat2:resend" {
            let single = singleAnswerValue(value).lowercased()
            let outcome: String
            switch single {
            case "resend": outcome = "resend"
            case "dropped", "drop": outcome = "dropped"
            default:
                throw GoatCoreError.rpcFailure(message: "Resend answer requires 'resend' or 'dropped'.")
            }
            payload["outcome"] = outcome
        } else if answers.count == 1, let (questionID, value) = answers.first, questionID == "goat2:decision:text" {
            let text = singleAnswerValue(value)
            guard !text.isEmpty else {
                throw GoatCoreError.rpcFailure(message: "Decision answer cannot be empty.")
            }
            payload["outcome"] = "answered"
            payload["text"] = text
        } else if answers.count == 1, let (questionID, value) = answers.first, questionID == "goat2:decision" {
            let raw = singleAnswerValue(value)
            guard !raw.isEmpty else {
                throw GoatCoreError.rpcFailure(message: "Decision answer requires a non-empty optionId.")
            }
            if let metaOptions, !metaOptions.isEmpty {
                if let matched = metaOptions.first(where: {
                    $0.id == raw || $0.id.caseInsensitiveCompare(raw) == .orderedSame
                        || $0.label.caseInsensitiveCompare(raw) == .orderedSame
                }) {
                    payload["outcome"] = "decided"
                    payload["optionId"] = matched.id
                } else {
                    payload["outcome"] = "answered"
                    payload["text"] = raw
                }
            } else {
                payload["outcome"] = "decided"
                payload["optionId"] = raw
            }
        } else {
            var wireAnswers: [String: Any] = [:]
            for (questionID, answer) in answers {
                switch answer {
                case .text(let value):
                    wireAnswers[questionID] = value
                case .choices(let values):
                    wireAnswers[questionID] = values
                }
            }
            payload["outcome"] = "answered"
            payload["answers"] = wireAnswers
        }
    }

    public func dismissDecisionQuestion(decisionID: String) async throws {
        let target = try resolveInboxRPCTarget(decisionID: decisionID)
        let clientRequestID = UUID().uuidString
        var payload: [String: Any] = [
            "threadId": target.rawThreadID,
            "requestId": target.requestID,
            "outcome": ThreadApprovalDecision.cancel.rawValue,
        ]
        if let machine = target.remoteMachineWire { payload["machine"] = machine }
        let paramsJSON = LiveGoatCoreClientProjections.encodeJSON(payload)
        let resolvedRoute = try? resolveCanonicalRPCRoute(environmentID: target.environmentID, method: "resolve_request", paramsJSON: paramsJSON)
        if resolvedRoute == nil {
            let offlineTarget = resolveOfflineApprovalOutboxTarget(for: target)
            if payload["machine"] == nil, let machine = offlineTarget.machineWire {
                payload["machine"] = machine
            }
            let outboxPayloadJSON = LiveGoatCoreClientProjections.encodeJSON(payload)
            _ = try bridge.enqueueOutbox(
                entryID: "dismiss-\(target.requestID)-\(clientRequestID)",
                clientRequestID: clientRequestID,
                environmentID: offlineTarget.environmentID,
                scopeID: target.rawThreadID,
                kind: .offlineApproval,
                payloadJSON: outboxPayloadJSON,
                attachmentPaths: []
            )
            return
        }
        _ = try await performCanonicalRPC(
            environmentID: target.environmentID,
            method: "resolve_request",
            paramsJSON: paramsJSON,
            clientRequestID: clientRequestID
        )
    }

    private static func singleAnswerValue(_ answer: ThreadUserInputAnswer) -> String {
        switch answer {
        case .text(let value):
            return value.trimmingCharacters(in: .whitespacesAndNewlines)
        case .choices(let values):
            return values.count == 1 ? values[0].trimmingCharacters(in: .whitespacesAndNewlines) : ""
        }
    }

    public func snoozeInboxItem(itemID: String, durationLabel: String) async throws {
        let (envID, rawThreadID) = try resolveDecisionTarget(decisionID: itemID)
        let scoped = HostScopedThreadID.format(environmentID: envID, threadID: rawThreadID)
        let target = try resolveThreadListTarget(for: scoped, remoteCapability: \.remoteThreadCommands)
        var params: [String: Any] = [
            "threadId": target.rawThreadID,
            "snoozedUntil": LiveGoatCoreClientProjections.snoozedUntilRFC3339(durationLabel: durationLabel),
        ]
        if let machine = target.remoteMachineWire { params["machine"] = machine }
        _ = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "snooze_thread",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: UUID().uuidString
        )
    }

    public func unsnoozeInboxItem(itemID: String) async throws {
        let (envID, rawThreadID) = try resolveDecisionTarget(decisionID: itemID)
        let scoped = HostScopedThreadID.format(environmentID: envID, threadID: rawThreadID)
        try await unsnoozeThread(threadID: scoped)
    }

    public func markInboxItemRead(itemID: String) async throws {
        let (envID, rawThreadID) = try resolveDecisionTarget(decisionID: itemID)
        let scoped = HostScopedThreadID.format(environmentID: envID, threadID: rawThreadID)
        try await markThreadRead(threadID: scoped, visitedAt: nil)
    }

    public func markAllInboxRead() async throws {
        var targetScopedIDs: [String] = []
        var seen = Set<String>()
        let cachedItems = (try? bridge.listActivityItems(environmentID: nil)) ?? []
        for item in cachedItems where item.unread {
            let scoped = HostScopedThreadID.format(environmentID: item.environmentID, threadID: item.threadID)
            if seen.insert(scoped).inserted { targetScopedIDs.append(scoped) }
        }
        let now = Date()
        for summary in frames.liveThreads() {
            let rec = frames.threadList.lifecycleRecord(forScopedID: summary.id)
            // Skip threads with open asks (matches RN `selectPriorityClear`, threadListPriority.ts:256-287).
            if (rec?.openAsks ?? 0) > 0 { continue }
            let life = frames.threadList.buildThreadListLifecycle(
                forScopedID: summary.id,
                hasLocalOutboxSend: false,
                isConnected: true,
                now: now
            )
            if (summary.unreadCount > 0 || life.isWoke), seen.insert(summary.id).inserted {
                targetScopedIDs.append(summary.id)
            }
        }
        try await markAllThreadsRead(threadIDs: targetScopedIDs, visitedAt: nil)
    }

    // MARK: - Path 3 & 4: Thread Detail, Streaming Feed & Send-First Outbox

    public func loadThreadDetail(threadID: String, machineID: String?) async throws -> ThreadDetailSnapshot {
        let target = try resolveReadPageTarget(threadID: threadID, machineID: machineID)
        let envID = target.transportEnvironmentID
        let logicalEnvID = target.logicalEnvironmentID
        let scoped = target.cacheScopedID

        // A focused thread screen owns the active surface (RN `penActiveScope.ts`); a load, also of a covered thread,
        // sets its own surface only while no screen claimed one. Read and published under the lock a claim takes.
        surfaceLock.withLock {
            let surface = focusedThreadSurface ?? NativeClientSurface.thread(environmentID: logicalEnvID, threadID: target.wireThreadID)
            bridge.setActiveSurface(surface)
            suspensionParticipant.recordForegroundSurface(surface)
        }

        let isOffline = lock.withLock { socketIDByEnv[envID] == nil }
        var pageJSON: String?
        if !isOffline {
            ensureThreadSubscribed(
                environmentID: envID,
                rawThreadID: target.wireThreadID,
                remoteMachineWire: target.remoteMachineWire
            )
            if let remoteNodeID = target.remoteMachineNodeID {
                if frames.threadList.lifecycleRecord(forScopedID: scoped) == nil {
                    frames.seedProvisionalLifecycle(
                        LiveThreadCardLifecycleRecord(
                            transportEnvironmentID: envID,
                            rawThreadID: target.wireThreadID,
                            appliedSeq: 0,
                            settled: false,
                            snoozedUntil: nil,
                            snoozedAtMs: nil,
                            wokeAt: nil,
                            wokeAtMs: nil,
                            unread: false,
                            openAsks: 0,
                            isWorking: false,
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
                            branch: nil,
                            remoteMachineNodeID: remoteNodeID,
                            remoteMachineName: target.remoteMachineName ?? remoteNodeID,
                            autoSettleDisabled: false,
                            providerInstanceID: nil
                        ),
                        forScopedID: scoped
                    )
                }
            }
            let params = buildReadPageParamsJSON(
                target: target,
                before: UInt64(LiveGoatCoreClientProjections.maxSafeWireInteger),
                limit: ThreadHistoryPageMerger.defaultPageLimit
            )
            if let remoteNodeID = target.remoteMachineNodeID,
               (frames.catalog.liveModelsByEnvironment()[logicalEnvID]?.models.isEmpty ?? true) {
                async let hydrateTask: Void = ensureRemoteProvidersHydrated(
                    transportEnvironmentID: envID,
                    remoteNodeID: remoteNodeID,
                    remoteMachineName: target.remoteMachineName
                )
                pageJSON = try await performCanonicalRPC(environmentID: envID, method: "read_page", paramsJSON: params)
                await hydrateTask
            } else {
                pageJSON = try await performCanonicalRPC(environmentID: envID, method: "read_page", paramsJSON: params)
            }
        }

        let parsedPage = mergeLatestPageParsedWithHistoryCache(
            scoped: scoped,
            pageJSON: pageJSON
        )
        let summaryMachineIDOverride: String? = (
            machineID == envID
                && target.remoteMachineNodeID != nil
                && Self.parseRemoteThreadPrefix(HostScopedThreadID.rawThreadID(from: threadID)) != nil
        ) ? envID : nil
        return try await buildThreadDetailSnapshot(
            environmentID: logicalEnvID,
            transportEnvironmentID: envID,
            remoteMachineNodeID: target.remoteMachineNodeID,
            remoteMachineName: target.remoteMachineName,
            summaryMachineIDOverride: summaryMachineIDOverride,
            rawThreadID: target.wireThreadID,
            wireThreadID: target.wireThreadID,
            scoped: scoped,
            isOffline: isOffline,
            parsedPage: parsedPage
        )
    }

    public func loadThreadChrome(threadID: String) async throws -> ThreadChromeSnapshot {
        let route = try resolveDevSurfaceThreadRoute(scopedOrRawThreadID: threadID)
        let envID = route.transportEnvID
        let logicalEnvID = route.logicalEnvID
        let rawThreadID = route.rawThreadID
        let isRemote = route.remoteMachine != nil
        let summary = try await fetchThreadSummary(environmentID: logicalEnvID, rawThreadID: rawThreadID, fallbackPinned: nil, fallbackArchived: nil)
        let meta = frames.threadCardMetadata(
            environmentID: envID,
            rawThreadID: rawThreadID,
            remoteMachineNodeID: route.remoteMachine?.nodeID
        )
        let resolvedProjectID = meta?.projectID ?? (summary.projectID.isEmpty ? nil : summary.projectID)
        let workspaceAvailable = (meta?.workspaceRoot ?? summary.projectWorkspaceRoot) != nil
        let sideChatRole: ThreadSideChatRole
        if let parentID = meta?.sideChatOfThreadID ?? summary.sideChatOfThreadID {
            sideChatRole = .sideChat(hasParent: !parentID.isEmpty, canArchive: true, subtitle: nil)
        } else {
            sideChatRole = .mainThread(canOpen: false)
        }
        let mergeBackTarget: ThreadMergeBackTarget? = {
            guard !isRemote,
                  summary.lineageRelationship == "fork",
                  let parentID = summary.lineageParentThreadID?.trimmingCharacters(in: .whitespacesAndNewlines),
                  !parentID.isEmpty,
                  summary.runState != .running,
                  summary.runState != .needsApproval,
                  frames.botSettings.runtimeStore.activeRunID(environmentID: logicalEnvID, rawThreadID: rawThreadID) == nil else {
                return nil
            }
            return ThreadMergeBackTarget(targetThreadID: parentID, runID: nil)
        }()
        return ThreadChromeSnapshot(
            threadID: HostScopedThreadID.format(environmentID: logicalEnvID, threadID: rawThreadID),
            projectId: resolvedProjectID,
            isDraft: false,
            hasThread: true,
            currentBranch: meta?.currentBranch,
            localWorkspaceAvailable: workspaceAvailable,
            canOpenFiles: workspaceAvailable,
            canOpenTerminal: workspaceAvailable,
            canOperateTerminal: workspaceAvailable,
            mergeBackAvailable: mergeBackTarget != nil,
            mergeBackTarget: mergeBackTarget,
            isRemoteMachineThread: isRemote,
            sideChat: sideChatRole
        )
    }

    public func sendMessage(
        threadID: String,
        text: String,
        attachments: [ComposerAttachmentItem],
        configuration: ComposerConfiguration?
    ) async throws -> ThreadMessageItem {
        try await dispatchMessage(
            threadID: threadID,
            text: text,
            attachments: attachments,
            configuration: configuration,
            dispatchMode: .auto
        ).message
    }

    /// Resolves send target for direct, card-relayed, fleet-peer, and explicit `goat2-remote:<node>:<id>` threads.
    private func resolveDispatchMediaTarget(scopedOrRawThreadID: String) throws -> LiveSentMediaTarget {
        let trimmed = scopedOrRawThreadID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Thread ID cannot be empty.")
        }
        let parsedScope = HostScopedThreadID.parse(trimmed)
        let rawPart = parsedScope?.threadID ?? trimmed
        if let remote = Self.parseRemoteThreadPrefix(rawPart) {
            let scopedRemote = HostScopedThreadID.format(environmentID: remote.nodeID, threadID: remote.rawThreadID)
            if let card = frames.threadList.lifecycleRecord(forScopedID: scopedRemote),
               let remoteNode = card.remoteMachineNodeID
            {
                let name = Self.sanitizedMediaMachineName(card.remoteMachineName ?? remoteNode, fallback: remoteNode)
                return LiveSentMediaTarget(
                    transportEnvironmentID: card.transportEnvironmentID,
                    threadEnvironmentID: remoteNode,
                    rawThreadID: card.rawThreadID,
                    remoteMachine: RemoteMachineWireTarget(nodeID: remoteNode, name: name)
                )
            }
            let transportEnv = try resolveEnvironmentID(explicit: parsedScope?.environmentID)
            let knownName = frames.catalog.fleetPeer(nodeID: remote.nodeID)?.label
                ?? lock.withLock { pairedMachines.values.first(where: { $0.nodeID == remote.nodeID })?.displayName }
            let name = Self.sanitizedMediaMachineName(knownName ?? remote.nodeID, fallback: remote.nodeID)
            return LiveSentMediaTarget(
                transportEnvironmentID: transportEnv,
                threadEnvironmentID: remote.nodeID,
                rawThreadID: remote.rawThreadID,
                remoteMachine: RemoteMachineWireTarget(nodeID: remote.nodeID, name: name)
            )
        }
        return try resolveSentMediaTarget(scopedOrRawThreadID: trimmed)
    }

    public func dispatchMessage(
        threadID: String,
        text: String,
        attachments: [ComposerAttachmentItem],
        configuration: ComposerConfiguration?,
        dispatchMode: ComposerDispatchMode
    ) async throws -> ComposerDispatchResult {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty || !attachments.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Message text cannot be empty.")
        }
        let target = try resolveDispatchMediaTarget(scopedOrRawThreadID: threadID)
        let envID = target.transportEnvironmentID
        let rawThreadID = target.rawThreadID
        let scoped = HostScopedThreadID.format(environmentID: target.threadEnvironmentID, threadID: rawThreadID)
        let cacheScoped = HostScopedThreadID.format(environmentID: envID, threadID: HostScopedThreadID.rawThreadID(from: threadID))
        let resolvedConfig = configuration ?? lock.withLock {
            composerConfigByScopedThread[scoped] ?? composerConfigByScopedThread[cacheScoped]
        }
        let clientRequestID = UUID().uuidString
        let entryID = "outbox-\(clientRequestID)"

        let isInitiallyConnected = lock.withLock {
            socketIDByEnv[envID] != nil && !revokedEnvIDs.contains(envID)
        }
        if !attachments.isEmpty && !isInitiallyConnected {
            throw GoatCoreError.environmentOffline(environmentID: envID)
        }

        var uploadedWire: [[String: Any]] = []
        var optimisticAttachments: [ThreadMessageAttachment] = []
        if !attachments.isEmpty {
            try Self.prevalidateAttachmentsForInput(attachments)
            uploadedWire.reserveCapacity(attachments.count)
            optimisticAttachments.reserveCapacity(attachments.count)
            let uploadThreadID: String? = target.remoteMachineWire == nil ? rawThreadID : nil
            var totalUploadedImageBytes: UInt64 = 0
            for item in attachments {
                let uploaded = try await uploadComposerAttachment(
                    transportEnvironmentID: envID,
                    threadID: uploadThreadID,
                    attachment: item,
                    progress: { _ in }
                )
                if uploaded.metadata.type == "image" {
                    let (nextTotal, overflow) = totalUploadedImageBytes.addingReportingOverflow(uploaded.metadata.sizeBytes)
                    guard !overflow, nextTotal <= Self.maxImageBytesPerInput else {
                        throw GoatCoreError.rpcFailure(
                            message: "Attached images exceed the 80 MB per-message limit."
                        )
                    }
                    totalUploadedImageBytes = nextTotal
                }
                uploadedWire.append(uploaded.metadata.wireDictionary())
                optimisticAttachments.append(
                    ThreadMessageAttachment(
                        id: uploaded.metadata.id,
                        kind: ThreadMessageAttachmentKind(rawType: uploaded.metadata.type),
                        name: uploaded.metadata.name,
                        mimeType: uploaded.metadata.mimeType,
                        sizeBytes: Int(clamping: uploaded.metadata.sizeBytes),
                        localPreviewData: uploaded.localPreviewData
                    )
                )
            }
        }

        // Recheck connectivity after multi-second attachment uploads before touching SQLite outbox.
        let isConnected = lock.withLock {
            socketIDByEnv[envID] != nil && !revokedEnvIDs.contains(envID)
        }
        if !attachments.isEmpty && !isConnected {
            throw GoatCoreError.environmentOffline(environmentID: envID)
        }

        var payload: [String: Any] = [
            "threadId": rawThreadID,
            "text": trimmed,
            "mode": LiveGoatCoreClientProjections.wireInputMode(for: resolvedConfig, dispatchMode: dispatchMode),
        ]
        if let machine = target.remoteMachineWire {
            payload["machine"] = machine
        }
        if !uploadedWire.isEmpty {
            payload["attachments"] = uploadedWire
        }
        let payloadJSON = LiveGoatCoreClientProjections.encodeJSON(payload)

        let attachmentPaths = attachments.map(\.localURI)
        _ = try bridge.enqueueOutbox(
            entryID: entryID,
            clientRequestID: clientRequestID,
            environmentID: envID,
            scopeID: rawThreadID,
            kind: .threadMessage,
            payloadJSON: payloadJSON,
            attachmentPaths: attachmentPaths
        )
        Self.recordLocalOutboxAttachmentPaths(attachmentPaths, for: entryID)
        lock.withLock {
            outboxEmptyConfirmedEnvs.remove(envID)
            outboxGenerationByEnv[envID] = (outboxGenerationByEnv[envID] ?? 0) &+ 1
            outboxScopeByEntryID[entryID] = (
                environmentID: envID,
                threadID: rawThreadID,
                clientRequestID: clientRequestID,
                payloadJSON: payloadJSON
            )
            if outboxScopeByEntryID.count > Self.maxCachedScopedThreads {
                let excess = outboxScopeByEntryID.count - Self.maxCachedScopedThreads
                for key in outboxScopeByEntryID.keys.prefix(excess) {
                    outboxScopeByEntryID.removeValue(forKey: key)
                }
            }
        }

        var resolvedMessageID = clientRequestID
        if isConnected {
            do {
                let rpcJSON = try await performCanonicalRPC(
                    environmentID: envID,
                    method: "send_input",
                    paramsJSON: payloadJSON,
                    clientRequestID: clientRequestID
                )
                try? bridge.ackOutboxDelivered(clientRequestID: clientRequestID)
                _ = lock.withLock { outboxScopeByEntryID.removeValue(forKey: entryID) }
                Self.removeLocalOutboxAttachmentPaths(for: entryID)
                if let serverInputID = LiveGoatCoreClientProjections.extractInputID(from: rpcJSON) {
                    resolvedMessageID = serverInputID
                }
            } catch {
                // Clean up the just-enqueued outbox entry so callers (ThreadDetailViewModel) never
                // leave a duplicate/phantom SQLite outbox row on offline drop or RPC rejection.
                _ = try? bridge.cancelOutbox(entryID: entryID)
                _ = lock.withLock { outboxScopeByEntryID.removeValue(forKey: entryID) }
                Self.removeLocalOutboxAttachmentPaths(for: entryID)
                throw error
            }
        }

        let now = Date()
        let message = ThreadMessageItem(
            id: resolvedMessageID,
            role: .user,
            authorLabel: "You",
            body: trimmed,
            timestampLabel: "",
            isStreaming: false,
            createdAt: now,
            updatedAt: now,
            localTime: isConnected ? .now : .sending,
            attachments: optimisticAttachments
        )
        let runState: ComposerRunState = isConnected
            ? ComposerRunState(phase: .running, canSteer: true, canStop: true, queueCount: dispatchMode == .queue ? 1 : 0)
            : .idle
        return ComposerDispatchResult(message: message, runState: runState)
    }

    public func resumeThread(threadID: String) async throws -> ThreadDetailSnapshot {
        let target = try resolveReadPageTarget(threadID: threadID, machineID: nil)
        let envID = target.transportEnvironmentID
        var payload: [String: Any] = ["threadId": target.wireThreadID]
        if let machine = target.remoteMachineWire {
            payload["machine"] = machine
        }
        let params = LiveGoatCoreClientProjections.encodeJSON(payload)
        _ = try await performCanonicalRPC(
            environmentID: envID,
            method: "resume_queue",
            paramsJSON: params,
            clientRequestID: UUID().uuidString
        )
        return try await loadThreadDetail(threadID: threadID, machineID: nil)
    }

    public func stopThreadRun(threadID: String) async throws -> ThreadDetailSnapshot {
        let target = try resolveReadPageTarget(threadID: threadID, machineID: nil)
        let envID = target.transportEnvironmentID
        var payload: [String: Any] = ["threadId": target.wireThreadID]
        if let machine = target.remoteMachineWire {
            payload["machine"] = machine
        }
        let params = LiveGoatCoreClientProjections.encodeJSON(payload)
        _ = try await performCanonicalRPC(
            environmentID: envID,
            method: "stop_thread",
            paramsJSON: params,
            clientRequestID: UUID().uuidString
        )
        return try await loadThreadDetail(threadID: threadID, machineID: nil)
    }

    public func updateComposerConfiguration(
        threadID: String,
        configuration: ComposerConfiguration
    ) async throws -> ComposerConfiguration {
        try await updateComposerConfiguration(threadID: threadID, machineID: nil, configuration: configuration)
    }

    public func updateComposerConfiguration(
        threadID: String,
        machineID: String?,
        configuration: ComposerConfiguration
    ) async throws -> ComposerConfiguration {
        let target = try resolveReadPageTarget(threadID: threadID, machineID: machineID)
        let envID = target.transportEnvironmentID
        let remoteNodeID = target.remoteMachineNodeID
        let rawThreadID = target.wireThreadID
        let scoped = target.cacheScopedID
        guard lock.withLock({ socketIDByEnv[envID] != nil }) else {
            throw GoatCoreError.environmentOffline(environmentID: envID)
        }
        let availableModels = resolvedAvailableModels(transportEnvID: envID, remoteMachineNodeID: remoteNodeID)
        let priorEngine = frames.threadCardMetadata(
            environmentID: envID,
            rawThreadID: rawThreadID,
            remoteMachineNodeID: remoteNodeID
        )?.engine
        var enriched = configuration
        var expectedOptions = configuration.optionSelections
        var params: [String: Any] = [
            "threadId": target.wireThreadID,
            "runtimeMode": enriched.runtimeMode.rawValue,
            "interactionMode": enriched.interactionMode.rawValue,
        ]
        if let machine = target.remoteMachineWire {
            params["machine"] = machine
        }
        if !enriched.modelID.isEmpty, enriched.modelID != "default" {
            let resolved = LiveThreadEngineConfig.resolveModelSelection(
                for: enriched,
                priorEngine: priorEngine,
                availableModels: availableModels,
                catalogFallbackInstanceID: nil
            )
            enriched = resolved.sanitizedConfig
            expectedOptions = resolved.resolvedOptions
            var selection: [String: Any] = [
                "instanceId": resolved.instanceID,
                "model": enriched.modelID,
            ]
            if !resolved.wireOptions.isEmpty {
                selection["options"] = resolved.wireOptions
            }
            params["modelSelection"] = selection
        }
        let preWriteMaxSeq = lock.withLock { maxSeqByScopedThread[scoped] ?? 0 }
        let (writeID, previousPending) = LivePendingComposerConfigStore.shared.beginWrite(
            client: self,
            scoped: scoped,
            target: enriched,
            expectedOptions: expectedOptions,
            priorEngine: priorEngine,
            preWriteMaxSeq: preWriteMaxSeq
        )
        let previousStoredConfig = lock.withLock { composerConfigByScopedThread[scoped] }
        let previousStoredBaseline = frames.catalog.composerConfigBaseline(forScopedThread: scoped)
        lock.withLock {
            composerConfigByScopedThread[scoped] = enriched
        }
        frames.catalog.setComposerConfigBaseline(priorEngine, forScopedThread: scoped)
        do {
            _ = try await performCanonicalRPC(
                environmentID: envID,
                method: "change_thread",
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
                clientRequestID: UUID().uuidString
            )
        } catch {
            let rolledBackLatest = LivePendingComposerConfigStore.shared.rollbackWrite(
                client: self,
                scoped: scoped,
                writeID: writeID,
                previous: previousPending
            )
            if rolledBackLatest {
                lock.withLock {
                    if let previousStoredConfig {
                        composerConfigByScopedThread[scoped] = previousStoredConfig
                    } else {
                        composerConfigByScopedThread.removeValue(forKey: scoped)
                    }
                }
                frames.catalog.setComposerConfigBaseline(previousStoredBaseline, forScopedThread: scoped)
            }
            throw error
        }
        let postWriteEngine = frames.threadCardMetadata(
            environmentID: envID,
            rawThreadID: rawThreadID,
            remoteMachineNodeID: remoteNodeID
        )?.engine
        let stillPending = LivePendingComposerConfigStore.shared.completeWrite(
            client: self,
            scoped: scoped,
            writeID: writeID,
            postWriteEngine: postWriteEngine
        )
        if !stillPending {
            if postWriteEngine?.matchesConfiguration(enriched, expectedOptions: expectedOptions) == true {
                lock.withLock { _ = composerConfigByScopedThread.removeValue(forKey: scoped) }
                frames.catalog.setComposerConfigBaseline(nil, forScopedThread: scoped)
            }
        } else {
            lock.withLock {
                composerConfigByScopedThread[scoped] = enriched
            }
            frames.catalog.setComposerConfigBaseline(postWriteEngine ?? priorEngine, forScopedThread: scoped)
        }
        return enriched
    }
}
