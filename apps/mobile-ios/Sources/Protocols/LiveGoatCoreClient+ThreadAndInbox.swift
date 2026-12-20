import Foundation

/// Paths 3, 4, and 5 on `LiveGoatCoreClient`:
/// - Path 3: Thread feed (`subscribe_thread` + `read_page` with `before` & `lines` + active Markdown tail)
/// - Path 4: Message send (Rust send-first outbox + `send_input` `InputMode` + `cancel_queued` `inputId`)
/// - Path 5: Priority Inbox approvals & questions (`resolve_request` `outcome` + offline approval outbox + RFC3339 snooze)
extension LiveGoatCoreClient {
    // MARK: - Path 5: Priority Inbox

    public func resolveDecision(decisionID: String, action: InboxDecisionAction) async throws {
        let meta = frames.inboxResolutionMeta(for: decisionID)
        let (envID, rawThreadID) = try resolveDecisionTarget(decisionID: decisionID)
        let requestID = meta?.requestID ?? decisionID
        let outcome = action.providerDecision.rawValue
        let clientRequestID = UUID().uuidString
        let paramsJSON = LiveGoatCoreClientProjections.encodeJSON([
            "threadId": rawThreadID,
            "requestId": requestID,
            "outcome": outcome,
        ])
        if lock.withLock({ socketIDByEnv[envID] == nil }) {
            _ = try bridge.enqueueOutbox(
                entryID: "approval-\(requestID)-\(clientRequestID)",
                clientRequestID: clientRequestID,
                environmentID: envID,
                scopeID: rawThreadID,
                kind: .offlineApproval,
                payloadJSON: paramsJSON,
                attachmentPaths: []
            )
            return
        }
        _ = try await performCanonicalRPC(
            environmentID: envID,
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
        let meta = frames.inboxResolutionMeta(for: decisionID)
        let (envID, rawThreadID) = try resolveDecisionTarget(decisionID: decisionID)
        let requestID = meta?.requestID ?? decisionID
        let matchedOption = meta?.options.first(where: {
            $0.id.caseInsensitiveCompare(trimmed) == .orderedSame
                || $0.label.caseInsensitiveCompare(trimmed) == .orderedSame
        })?.id
        var payload: [String: Any] = [
            "threadId": rawThreadID,
            "requestId": requestID,
            "text": trimmed,
        ]
        if meta?.source == "decision", let matchedOption {
            payload["outcome"] = "decided"
            payload["optionId"] = matchedOption
        } else {
            payload["outcome"] = "answered"
            if let qID = meta?.firstQuestionID, !qID.isEmpty {
                payload["answers"] = [qID: trimmed]
            }
        }
        let paramsJSON = LiveGoatCoreClientProjections.encodeJSON(payload)
        _ = try await performCanonicalRPC(
            environmentID: envID,
            method: "resolve_request",
            paramsJSON: paramsJSON,
            clientRequestID: UUID().uuidString
        )
    }

    public func answerDecision(decisionID: String, answers: [String: ThreadUserInputAnswer]) async throws {
        guard !answers.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Enter an answer before submitting.")
        }
        let meta = frames.inboxResolutionMeta(for: decisionID)
        let (envID, rawThreadID) = try resolveDecisionTarget(decisionID: decisionID)
        let requestID = meta?.requestID ?? decisionID

        var payload: [String: Any] = [
            "threadId": rawThreadID,
            "requestId": requestID,
        ]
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
        } else if answers.count == 1, let (questionID, value) = answers.first, questionID == "goat2:decision" {
            let optionID = singleAnswerValue(value)
            guard !optionID.isEmpty else {
                throw GoatCoreError.rpcFailure(message: "Decision answer requires a non-empty optionId.")
            }
            payload["outcome"] = "decided"
            payload["optionId"] = optionID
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
        let paramsJSON = LiveGoatCoreClientProjections.encodeJSON(payload)
        _ = try await performCanonicalRPC(
            environmentID: envID,
            method: "resolve_request",
            paramsJSON: paramsJSON,
            clientRequestID: UUID().uuidString
        )
    }

    public func dismissDecisionQuestion(decisionID: String) async throws {
        let meta = frames.inboxResolutionMeta(for: decisionID)
        let (envID, rawThreadID) = try resolveDecisionTarget(decisionID: decisionID)
        let requestID = meta?.requestID ?? decisionID
        let clientRequestID = UUID().uuidString
        let paramsJSON = LiveGoatCoreClientProjections.encodeJSON([
            "threadId": rawThreadID,
            "requestId": requestID,
            "outcome": ThreadApprovalDecision.cancel.rawValue,
        ])
        if lock.withLock({ socketIDByEnv[envID] == nil }) {
            _ = try bridge.enqueueOutbox(
                entryID: "dismiss-\(requestID)-\(clientRequestID)",
                clientRequestID: clientRequestID,
                environmentID: envID,
                scopeID: rawThreadID,
                kind: .offlineApproval,
                payloadJSON: paramsJSON,
                attachmentPaths: []
            )
            return
        }
        _ = try await performCanonicalRPC(
            environmentID: envID,
            method: "resolve_request",
            paramsJSON: paramsJSON,
            clientRequestID: clientRequestID
        )
    }

    private func singleAnswerValue(_ answer: ThreadUserInputAnswer) -> String {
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
        let envID = try resolveEnvironmentID(explicit: machineID ?? HostScopedThreadID.environmentID(from: threadID))
        let rawThreadID = HostScopedThreadID.rawThreadID(from: threadID)
        let scoped = HostScopedThreadID.format(environmentID: envID, threadID: rawThreadID)

        // A focused thread screen owns the active surface (RN `penActiveScope.ts`); a load, also of a covered thread,
        // sets its own surface only while no screen claimed one. Read and published under the lock a claim takes.
        surfaceLock.withLock {
            let surface = focusedThreadSurface ?? NativeClientSurface.thread(environmentID: envID, threadID: rawThreadID)
            bridge.setActiveSurface(surface)
            suspensionParticipant.recordForegroundSurface(surface)
        }

        let isOffline = lock.withLock { socketIDByEnv[envID] == nil }
        var pageJSON: String?
        if !isOffline {
            ensureThreadSubscribed(environmentID: envID, rawThreadID: rawThreadID)
            let params = LiveGoatCoreClientProjections.encodeJSON([
                "threadId": rawThreadID,
                "before": LiveGoatCoreClientProjections.maxSafeWireInteger,
                "limit": 100,
            ])
            pageJSON = try await performCanonicalRPC(environmentID: envID, method: "read_page", paramsJSON: params)
        }

        let activeMarkdown = bridge.activeMarkdownSnapshot(environmentID: envID, threadID: rawThreadID)
        let projected = LiveGoatCoreClientProjections.projectThreadPage(
            json: pageJSON,
            activeMarkdownOverride: activeMarkdown
        )
        for message in projected.messages {
            if let apprID = message.inlineApproval?.decisionID {
                frames.recordThreadRequestTarget(requestID: apprID, environmentID: envID, threadID: rawThreadID)
            }
            if let askID = message.askRequest?.decisionID {
                frames.recordThreadRequestTarget(requestID: askID, environmentID: envID, threadID: rawThreadID)
            }
        }
        if projected.maxSeq > 0 {
            lock.withLock {
                maxSeqByScopedThread[scoped] = max(maxSeqByScopedThread[scoped] ?? 0, projected.maxSeq)
            }
        }

        let outboxRecords = (try? bridge.listOutbox(environmentID: envID, scopeID: rawThreadID)) ?? []
        let outboxEntries = LiveGoatCoreClientProjections.projectOutboxEntries(outboxRecords)
        let summary = try await fetchThreadSummary(environmentID: envID, rawThreadID: rawThreadID, fallbackPinned: nil, fallbackArchived: nil)
        let cardMeta = frames.threadCardMetadata(environmentID: envID, rawThreadID: rawThreadID)
        let availableModels = frames.catalog.liveModelsByEnvironment()[envID]?.models ?? []
        let storedConfig = lock.withLock { composerConfigByScopedThread[scoped] }
        let storedBaseline = frames.catalog.composerConfigBaseline(forScopedThread: scoped)
        let config: ComposerConfiguration
        if let engine = cardMeta?.engine {
            if let storedConfig, storedBaseline == engine {
                config = LiveThreadEngineConfig.enrichLabel(for: storedConfig, availableModels: availableModels)
            } else {
                if storedConfig != nil || storedBaseline != nil {
                    lock.withLock { _ = composerConfigByScopedThread.removeValue(forKey: scoped) }
                    frames.catalog.setComposerConfigBaseline(nil, forScopedThread: scoped)
                }
                config = engine.toComposerConfiguration(availableModels: availableModels)
            }
        } else if let storedConfig {
            config = LiveThreadEngineConfig.enrichLabel(for: storedConfig, availableModels: availableModels)
        } else {
            config = ComposerConfiguration()
        }
        let isStreaming: Bool
        if projected.sawRunLifecycle && !projected.hasOpenRun {
            isStreaming = false
        } else {
            isStreaming = projected.hasOpenRun || summary.runState == .running || activeMarkdown != nil
        }
        let workspaceRoot = cardMeta?.workspaceRoot ?? summary.projectWorkspaceRoot
        let feedSource = LiveGoatCoreClientFeedProjection.projectFeedSource(
            json: pageJSON,
            messages: projected.messages,
            isStreamingActive: isStreaming
        )
        return ThreadDetailSnapshot(
            summary: summary,
            messages: projected.messages,
            activeModelLabel: config.modelLabel,
            composerConfig: config,
            availableModels: availableModels,
            autocompleteItems: [],
            outboxEntries: outboxEntries,
            isStreamingActive: isStreaming,
            isMachineOffline: isOffline,
            feed: feedSource,
            workspaceRoot: workspaceRoot
        )
    }

    public func loadThreadChrome(threadID: String) async throws -> ThreadChromeSnapshot {
        let (envID, rawThreadID) = try resolveEnvironmentAndThread(scopedOrRawThreadID: threadID)
        let summary = try await fetchThreadSummary(environmentID: envID, rawThreadID: rawThreadID, fallbackPinned: nil, fallbackArchived: nil)
        let meta = frames.threadCardMetadata(environmentID: envID, rawThreadID: rawThreadID)
        let resolvedProjectID = meta?.projectID ?? (summary.projectID.isEmpty ? nil : summary.projectID)
        let workspaceAvailable = (meta?.workspaceRoot ?? summary.projectWorkspaceRoot) != nil
        let sideChatRole: ThreadSideChatRole
        if let parentID = meta?.sideChatOfThreadID ?? summary.sideChatOfThreadID {
            sideChatRole = .sideChat(hasParent: !parentID.isEmpty, canArchive: true, subtitle: nil)
        } else {
            sideChatRole = .mainThread(canOpen: false)
        }
        return ThreadChromeSnapshot(
            threadID: HostScopedThreadID.format(environmentID: envID, threadID: rawThreadID),
            projectId: resolvedProjectID,
            isDraft: false,
            hasThread: true,
            currentBranch: meta?.currentBranch,
            localWorkspaceAvailable: workspaceAvailable,
            canOpenFiles: workspaceAvailable,
            canOpenTerminal: workspaceAvailable,
            canOperateTerminal: workspaceAvailable,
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
        let target = try resolveSentMediaTarget(scopedOrRawThreadID: threadID)
        let envID = target.transportEnvironmentID
        let rawThreadID = target.rawThreadID
        let scoped = HostScopedThreadID.format(environmentID: target.threadEnvironmentID, threadID: rawThreadID)
        let resolvedConfig = configuration ?? lock.withLock { composerConfigByScopedThread[scoped] }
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

        _ = try bridge.enqueueOutbox(
            entryID: entryID,
            clientRequestID: clientRequestID,
            environmentID: envID,
            scopeID: rawThreadID,
            kind: .threadMessage,
            payloadJSON: payloadJSON,
            attachmentPaths: attachments.map(\.localURI)
        )
        lock.withLock {
            outboxScopeByEntryID[entryID] = (
                environmentID: envID,
                threadID: rawThreadID,
                clientRequestID: clientRequestID,
                payloadJSON: payloadJSON
            )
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
                if let serverInputID = LiveGoatCoreClientProjections.extractInputID(from: rpcJSON) {
                    resolvedMessageID = serverInputID
                }
            } catch {
                // Clean up the just-enqueued outbox entry so callers (ThreadDetailViewModel) never
                // leave a duplicate/phantom SQLite outbox row on offline drop or RPC rejection.
                _ = try? bridge.cancelOutbox(entryID: entryID)
                _ = lock.withLock { outboxScopeByEntryID.removeValue(forKey: entryID) }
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
        let (envID, rawThreadID) = try resolveEnvironmentAndThread(scopedOrRawThreadID: threadID)
        let params = LiveGoatCoreClientProjections.encodeJSON(["threadId": rawThreadID])
        _ = try await performCanonicalRPC(
            environmentID: envID,
            method: "resume_queue",
            paramsJSON: params,
            clientRequestID: UUID().uuidString
        )
        return try await loadThreadDetail(threadID: threadID, machineID: envID)
    }

    public func stopThreadRun(threadID: String) async throws -> ThreadDetailSnapshot {
        let (envID, rawThreadID) = try resolveEnvironmentAndThread(scopedOrRawThreadID: threadID)
        let params = LiveGoatCoreClientProjections.encodeJSON(["threadId": rawThreadID])
        _ = try await performCanonicalRPC(
            environmentID: envID,
            method: "stop_thread",
            paramsJSON: params,
            clientRequestID: UUID().uuidString
        )
        return try await loadThreadDetail(threadID: threadID, machineID: envID)
    }

    public func updateComposerConfiguration(
        threadID: String,
        configuration: ComposerConfiguration
    ) async throws -> ComposerConfiguration {
        let (envID, rawThreadID) = try resolveEnvironmentAndThread(scopedOrRawThreadID: threadID)
        let scoped = HostScopedThreadID.format(environmentID: envID, threadID: rawThreadID)
        guard lock.withLock({ socketIDByEnv[envID] != nil }) else {
            throw GoatCoreError.environmentOffline(environmentID: envID)
        }
        let availableModels = frames.catalog.liveModelsByEnvironment()[envID]?.models ?? []
        let enriched = LiveThreadEngineConfig.enrichLabel(for: configuration, availableModels: availableModels)
        let priorEngine = frames.threadCardMetadata(environmentID: envID, rawThreadID: rawThreadID)?.engine
        var params: [String: Any] = [
            "threadId": rawThreadID,
            "runtimeMode": enriched.runtimeMode.rawValue,
            "interactionMode": enriched.interactionMode.rawValue,
        ]
        if !enriched.modelID.isEmpty, enriched.modelID != "default" {
            let instanceID = frames.catalog.providerInstanceID(forModelID: enriched.modelID, environmentID: envID) ?? "default"
            let matchedModel = availableModels.first(where: { $0.id == enriched.modelID })
            var selection: [String: Any] = [
                "instanceId": instanceID,
                "model": enriched.modelID,
            ]
            let wireOpts = LiveThreadEngineConfig.wireOptions(for: enriched, matchedModel: matchedModel)
            if !wireOpts.isEmpty {
                selection["options"] = wireOpts
            }
            params["modelSelection"] = selection
        }
        _ = try await performCanonicalRPC(
            environmentID: envID,
            method: "change_thread",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: UUID().uuidString
        )
        lock.withLock {
            composerConfigByScopedThread[scoped] = enriched
        }
        frames.catalog.setComposerConfigBaseline(priorEngine, forScopedThread: scoped)
        return enriched
    }

    public func queueOutboxMessage(
        threadID: String,
        text: String,
        attachments: [ComposerAttachmentItem]
    ) async throws -> OutboxMessageEntry {
        let (envID, rawThreadID) = try resolveEnvironmentAndThread(scopedOrRawThreadID: threadID)
        let clientRequestID = UUID().uuidString
        let entryID = "outbox-\(clientRequestID)"
        let payloadJSON = LiveGoatCoreClientProjections.encodeJSON([
            "threadId": rawThreadID,
            "text": text,
            "mode": "followup",
        ])
        _ = try bridge.enqueueOutbox(
            entryID: entryID,
            clientRequestID: clientRequestID,
            environmentID: envID,
            scopeID: rawThreadID,
            kind: .threadMessage,
            payloadJSON: payloadJSON,
            attachmentPaths: attachments.map(\.localURI)
        )
        lock.withLock {
            outboxScopeByEntryID[entryID] = (
                environmentID: envID,
                threadID: rawThreadID,
                clientRequestID: clientRequestID,
                payloadJSON: payloadJSON
            )
        }
        return OutboxMessageEntry(
            id: entryID,
            threadID: HostScopedThreadID.format(environmentID: envID, threadID: rawThreadID),
            text: text,
            attachments: attachments,
            createdAt: Date(),
            status: .queued
        )
    }

    public func retryOutboxMessage(entryID: String) async throws -> ThreadMessageItem {
        // Capture the original text and time before retry. The next dispatch can remove the
        // entry immediately, and a thread start must never be replayed as send_input.
        let creation: OutboxMessageEntry?
        if Self.newThreadMessageID(entryID: entryID) != nil {
            guard let record = try newThreadOutboxRecord(entryID: entryID),
                  let entry = LiveGoatCoreClientProjections.projectOutboxEntries([record]).first else {
                throw GoatCoreError.rpcFailure(message: "The pending thread is no longer available.")
            }
            creation = entry
        } else {
            creation = nil
        }
        let retried = try bridge.retryOutbox(entryID: entryID)
        guard retried else {
            throw GoatCoreError.rpcFailure(message: "Queued message '\(entryID)' could not be retried.")
        }
        if let creation {
            notifyPendingOutboxChanged()
            let queued = OutboxMessageEntry(
                id: entryID, threadID: creation.threadID, text: creation.text,
                attachments: creation.attachments, createdAt: creation.createdAt
            )
            return ThreadMessageItem(
                id: entryID, role: .user, authorLabel: "You", body: queued.text, timestampLabel: "",
                isStreaming: false, createdAt: queued.createdAt, localTime: .queued(queued)
            )
        }
        let tracked = lock.withLock { outboxScopeByEntryID[entryID] }
        var resolvedID = entryID
        if let tracked, lock.withLock({ socketIDByEnv[tracked.environmentID] != nil }) {
            let rpcJSON = try await performCanonicalRPC(
                environmentID: tracked.environmentID,
                method: "send_input",
                paramsJSON: tracked.payloadJSON,
                clientRequestID: tracked.clientRequestID
            )
            try? bridge.ackOutboxDelivered(clientRequestID: tracked.clientRequestID)
            _ = lock.withLock { outboxScopeByEntryID.removeValue(forKey: entryID) }
            if let serverInputID = LiveGoatCoreClientProjections.extractInputID(from: rpcJSON) {
                resolvedID = serverInputID
            }
        }
        let body = tracked.flatMap { LiveGoatCoreClientProjections.parseJSONObject($0.payloadJSON)?["text"] as? String } ?? ""
        let now = Date()
        return ThreadMessageItem(id: resolvedID, role: .user, authorLabel: "You", body: body, timestampLabel: "", isStreaming: false, createdAt: now, updatedAt: now, localTime: .now)
    }

    public func cancelOutboxMessage(entryID: String) async throws {
        guard try bridge.cancelOutbox(entryID: entryID) else {
            throw GoatCoreError.rpcFailure(message: "The queued message could not be removed.")
        }
        if let messageID = Self.newThreadMessageID(entryID: entryID) {
            _ = lock.withLock { newThreadEnqueuedByMessageID.removeValue(forKey: messageID) }
            notifyPendingOutboxChanged()
            return
        }
        let tracked = lock.withLock { outboxScopeByEntryID.removeValue(forKey: entryID) }
        if let tracked, lock.withLock({ socketIDByEnv[tracked.environmentID] != nil }) {
            let params = LiveGoatCoreClientProjections.encodeJSON([
                "threadId": tracked.threadID,
                "inputId": entryID,
            ])
            _ = try? await performCanonicalRPC(
                environmentID: tracked.environmentID,
                method: "cancel_queued",
                paramsJSON: params,
                clientRequestID: UUID().uuidString
            )
        }
    }
}
