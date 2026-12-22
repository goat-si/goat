import Foundation

/// Paths 3 and 4 on `LiveGoatCoreClient`:
/// - Path 3: Thread feed (`subscribe_thread` + `read_page` with `before` & `lines` + active Markdown tail)
/// - Path 4: Message send (Rust send-first outbox + `send_input` `InputMode` + `cancel_queued` `inputId`)
extension LiveGoatCoreClient {
    // MARK: - Path 3 & 4: Thread Detail, Streaming Feed & Send-First Outbox

    public func loadThreadDetail(threadID: String, machineID: String?) async throws -> ThreadDetailSnapshot {
        recoverInterruptedUploads()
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
        noteMessageSent(clientRequestID: clientRequestID, threadID: threadID)

        let isInitiallyConnected = lock.withLock {
            socketIDByEnv[envID] != nil && !revokedEnvIDs.contains(envID)
        }
        if !attachments.isEmpty && !isInitiallyConnected {
            throw GoatCoreError.environmentOffline(environmentID: envID)
        }

        var uploadedWire: [[String: Any]] = []
        var optimisticAttachments: [ThreadMessageAttachment] = []
        let journal = UploadingSendJournal.shared
        defer { if !attachments.isEmpty { journal.finish(entryID) } }
        if !attachments.isEmpty {
            try Self.prevalidateAttachmentsForInput(attachments)
            // On disk before the upload, which can take minutes. The text stays as written: the outbox prepares it for the
            // host. Like any message that waited, it is sent as a follow-up, because the turn it was meant for may be over.
            var waiting: [String: Any] = ["threadId": rawThreadID, "text": trimmed, "mode": "followup"]
            if let machine = target.remoteMachineWire { waiting["machine"] = machine }
            do {
                try journal.begin(
                    entryID: entryID, clientRequestID: clientRequestID, environmentID: envID, scopeID: rawThreadID,
                    payload: waiting, attachments: attachments
                )
                // The composer was cleared. Saved now, so that a restart does not show the message there as well.
                ComposerDraftStore.live.flushIfPending()
            } catch {
                GoatCoreLog.warning("Sending without a saved copy of the message: \(error)")
            }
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

        let preparedContext = ComposerContextSerializer.prepareForSend(
            text: trimmed,
            currentEnvironmentID: target.threadEnvironmentID
        )
        // A thread that collects follow-ups keeps collecting, unless the person picked Steer or Queue (RN followUpMode.ts).
        let collects = dispatchMode == .auto && threadTurnControl(threadID: threadID, machineID: nil)?.followUpMode == .collect
        var payload: [String: Any] = [
            "threadId": rawThreadID,
            "text": preparedContext.text,
            "mode": collects ? "collect" : LiveGoatCoreClientProjections.wireInputMode(for: resolvedConfig, dispatchMode: dispatchMode),
        ]
        if let machine = target.remoteMachineWire {
            payload["machine"] = machine
        }
        if !preparedContext.wireContextRecords.isEmpty {
            payload["contextRecords"] = preparedContext.wireContextRecords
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
        if !attachments.isEmpty { journal.finish(entryID) }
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
            LiveDirectSendLedger.shared.begin(clientRequestID)
            defer { LiveDirectSendLedger.shared.end(clientRequestID) }
            do {
                let rpcJSON = try await performCanonicalRPC(
                    environmentID: envID,
                    method: "send_input",
                    paramsJSON: payloadJSON,
                    clientRequestID: clientRequestID
                )
                LiveDirectSendLedger.shared.settle(clientRequestID)
                try? bridge.ackOutboxDelivered(clientRequestID: clientRequestID)
                _ = lock.withLock { outboxScopeByEntryID.removeValue(forKey: entryID) }
                Self.removeLocalOutboxAttachmentPaths(for: entryID)
                if let serverInputID = LiveGoatCoreClientProjections.extractInputID(from: rpcJSON) {
                    resolvedMessageID = serverInputID
                }
            } catch where Self.mayHaveReachedHost(error) {
                return keepCutOffMessage(
                    entryID: entryID, environmentID: envID, threadID: rawThreadID, scopedThreadID: cacheScoped,
                    text: trimmed, attachments: attachments
                )
            } catch {
                LiveDirectSendLedger.shared.settle(clientRequestID)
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
        let hasPendingUnconfirmedSwitch = lock.withLock { composerConfigByScopedThread[scoped] != nil }
            || frames.catalog.composerConfigBaseline(forScopedThread: scoped) != nil
        if !enriched.modelID.isEmpty, enriched.modelID != "default" {
            let resolved = LiveThreadEngineConfig.resolveModelSelection(
                for: enriched,
                priorEngine: priorEngine,
                availableModels: availableModels,
                catalogFallbackInstanceID: nil
            )
            let modelSelectionUnchanged: Bool
            if !hasPendingUnconfirmedSwitch, let priorEngine {
                let sameModel = priorEngine.modelID == resolved.sanitizedConfig.modelID
                let sameProvider = resolved.instanceID == "default"
                    || priorEngine.providerInstanceID == resolved.instanceID
                let sameOptions: Bool
                if !priorEngine.optionSelections.isEmpty {
                    sameOptions = LiveThreadEngineConfig.normalizedOptions(priorEngine.optionSelections)
                        == LiveThreadEngineConfig.normalizedOptions(resolved.resolvedOptions)
                } else {
                    let effectiveDefaultEffort = LiveThreadEngineConfig.defaultEffort(for: resolved.matchedModel) ?? .high
                    sameOptions = configuration.optionSelections.isEmpty
                        && configuration.effort == effectiveDefaultEffort
                }
                modelSelectionUnchanged = sameModel && sameProvider && sameOptions
            } else {
                modelSelectionUnchanged = false
            }

            if modelSelectionUnchanged, let priorEngine {
                enriched = resolved.sanitizedConfig
                enriched.optionSelections = priorEngine.optionSelections
                expectedOptions = priorEngine.optionSelections
            } else {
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
