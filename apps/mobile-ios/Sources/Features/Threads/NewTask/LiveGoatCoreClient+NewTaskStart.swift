import Foundation

extension LiveGoatCoreClient: NewTaskStartReplayClient {
    func enqueueNewThread(_ request: NewTaskEnqueueRequest, willStart: @Sendable (String) throws -> Void) async throws -> GoatThreadRef {
        if let existing = try await newThreadEnqueueStatus(messageId: request.messageId) { return existing }
        let envID = try requireExplicitEnvironmentID(request.environmentId)
        let text = Self.normalizeNewTaskDraft(NewTaskDraftNormalizationRequest(
            draftID: request.threadId, text: request.text, attachmentIDs: request.attachments.map(\.id)
        )).trimmedText
        guard lock.withLock({ socketIDByEnv[envID] != nil }) else { return try queueNewThread(request, text: text, environmentID: envID) }

        let payload: String
        do {
            var uploaded: [NewTaskUploadedAttachment] = []
            for item in request.attachments {
                uploaded.append(try await uploadDraftAttachment(transportEnvironmentId: envID, attachment: item, progress: { _ in }))
            }
            let params = try startParams(request, text: text, environmentID: envID, uploaded: uploaded)
            payload = LiveGoatCoreClientProjections.encodeJSON(try await placedStart(params, transportEnvironmentID: envID) ?? params)
            try willStart(payload)
        } catch { throw NewTaskStartRefused(reason: error) }
        let ref = try await sendStart(payload, commandID: request.commandId, threadID: request.threadId, environmentID: envID)
        cacheStartedThread(ref: ref, messageID: request.messageId, configuration: request.configuration)
        await rememberExecutionMachine(envID)
        notifyWorkspaceChanged()
        return ref
    }

    func replayNewThread(_ submission: NewTaskPendingSubmission, environmentID: String) async throws -> GoatThreadRef {
        let envID = try requireExplicitEnvironmentID(environmentID)
        guard let payload = submission.startParams else { throw GoatCoreError.coreBindingNotAttached(operation: "replayNewThread") }
        guard lock.withLock({ socketIDByEnv[envID] != nil }) else {
            return try addNewThreadToOutbox(
                payload, commandID: submission.commandId, messageID: submission.messageId, threadID: submission.threadId, environmentID: envID, files: []
            )
        }
        let ref = try await sendStart(payload, commandID: submission.commandId, threadID: submission.threadId, environmentID: envID)
        lock.withLock { newThreadEnqueuedByMessageID[submission.messageId] = ref }
        await rememberExecutionMachine(envID)
        notifyWorkspaceChanged()
        return ref
    }

    private func sendStart(_ payload: String, commandID: String, threadID: String, environmentID: String) async throws -> GoatThreadRef {
        do {
            let answer = try await performCanonicalRPCWithStructuredError(
                environmentID: environmentID, method: "start_thread", paramsJSON: payload, clientRequestID: commandID
            )
            return GoatThreadRef(environmentId: environmentID, threadId: Self.extractThreadID(from: answer) ?? threadID)
        } catch where NewTaskStartRefused.isDefinite(error) { throw NewTaskStartRefused(reason: error) }
    }

    private func startParams(
        _ request: NewTaskEnqueueRequest, text: String, environmentID: String, uploaded: [NewTaskUploadedAttachment]
    ) throws -> [String: Any] {
        try buildStartThreadParams(
            environmentID: environmentID, transportEnvironmentID: environmentID, remoteMachine: nil, projectId: request.projectId, cwd: request.cwd,
            workspace: request.workspace, configuration: request.configuration, text: text, uploadedAttachments: uploaded
        )
    }

    // MARK: While the computer is away

    /// The outbox entry names files on this phone. They are uploaded when it is delivered (prepareOutboxPayloadForSend).
    private func queueNewThread(_ request: NewTaskEnqueueRequest, text: String, environmentID: String) throws -> GoatThreadRef {
        var params = try startParams(request, text: text, environmentID: environmentID, uploaded: [])
        var files: [ComposerAttachmentItem] = []
        let entryID = Self.newThreadOutboxEntryID(messageId: request.messageId)
        if !request.attachments.isEmpty {
            try Self.prevalidateAttachmentsForInput(request.attachments)
            files = try NewTaskQueuedFiles.live.copy(request.attachments, entryID: entryID)
            params["attachments"] = Self.encodeLocalOutboxAttachments(files)
            params["title"] = LiveThreadTitleSeed.derive(
                text: ComposerContextWireSerializer.plainTextForTitleSeed(text),
                attachments: files.map { .init(type: $0.mimeType.lowercased().hasPrefix("image/") ? "image" : "file", name: $0.fileName) }
            )
        }
        do {
            let ref = try addNewThreadToOutbox(
                LiveGoatCoreClientProjections.encodeJSON(params), commandID: request.commandId, messageID: request.messageId,
                threadID: request.threadId, environmentID: environmentID, files: files
            )
            cacheStartedThread(ref: ref, messageID: request.messageId, configuration: request.configuration)
            return ref
        } catch {
            NewTaskQueuedFiles.live.remove(entryID)
            throw error
        }
    }

    private func addNewThreadToOutbox(
        _ payload: String, commandID: String, messageID: String, threadID: String, environmentID: String, files: [ComposerAttachmentItem]
    ) throws -> GoatThreadRef {
        let entryID = Self.newThreadOutboxEntryID(messageId: messageID), paths = files.map(\.localURI)
        _ = try bridge.enqueueOutbox(
            entryID: entryID, clientRequestID: commandID, environmentID: environmentID, scopeID: threadID, kind: .threadMessage,
            payloadJSON: payload, attachmentPaths: paths
        )
        Self.recordLocalOutboxAttachmentPaths(paths, for: entryID)
        invalidateOutboxEmptyCache(for: environmentID)
        let ref = GoatThreadRef(environmentId: environmentID, threadId: threadID)
        lock.withLock { newThreadEnqueuedByMessageID[messageID] = ref }
        notifyPendingOutboxChanged()
        notifyWorkspaceChanged()
        return ref
    }

    /// Runs with loadNewTaskContext, so at every launch and after every connection change.
    func sweepQueuedNewTaskFiles() {
        guard !hasPendingHydrationRetry else { return }
        let machines = lock.withLock { machineOrder }
        guard let waiting = try? machines.flatMap({ try bridge.listOutbox(environmentID: $0, scopeID: "").map(\.entryID) }) else { return }
        NewTaskQueuedFiles.live.sweep(waiting: Set(waiting))
    }
}
