import Foundation

extension NewTaskDraftViewModel {
    /// Retries a failed (or pending) attachment upload on a fleet draft (RN `composer-attachment-uploads.ts:72-76`).
    public func retry(attachmentId: String) {
        guard canOperate,
              let target = fleetTarget,
              let fleetClient,
              let item = attachments.first(where: { $0.id == attachmentId })
        else { return }
        startAttachmentUpload(item, target: target, client: fleetClient)
    }

    /// Synchronizes active fleet attachment uploads with the current draft's attachments and transport target.
    func syncFleetUploads() {
        let items = record?.attachmentItems ?? []
        let validIDs = Set(items.map(\.id))

        for id in Array(attachmentUploadStates.keys) where !validIDs.contains(id) {
            if case .uploaded(let uploaded) = attachmentUploadStates[id] {
                scheduleDeleteUploadedAttachment(uploaded)
            }
            uploadTaskBag.remove(for: id)
            uploadGenerations[id] = (uploadGenerations[id] ?? 0) &+ 1
            attachmentUploadStates.removeValue(forKey: id)
        }

        guard let target = fleetTarget, let fleetClient else {
            activeUploadTransportID = nil
            uploadTaskBag.cancelAll()
            for id in Array(attachmentUploadStates.keys) {
                if case .uploaded(let uploaded) = attachmentUploadStates[id] {
                    scheduleDeleteUploadedAttachment(uploaded)
                }
                uploadGenerations[id] = (uploadGenerations[id] ?? 0) &+ 1
                attachmentUploadStates.removeValue(forKey: id)
            }
            return
        }

        if activeUploadTransportID != target.transportEnvironmentId {
            activeUploadTransportID = target.transportEnvironmentId
            uploadTaskBag.cancelAll()
            for id in Array(attachmentUploadStates.keys) {
                if case .uploaded(let uploaded) = attachmentUploadStates[id] {
                    scheduleDeleteUploadedAttachment(uploaded)
                }
                uploadGenerations[id] = (uploadGenerations[id] ?? 0) &+ 1
                attachmentUploadStates.removeValue(forKey: id)
            }
        }

        for item in items {
            switch attachmentUploadStates[item.id] {
            case .uploaded(let uploaded) where uploaded.transportEnvironmentId == target.transportEnvironmentId:
                continue
            case .uploading, .failed:
                continue
            case .uploaded, .idle, .none:
                startAttachmentUpload(item, target: target, client: fleetClient)
            }
        }
    }

    private func startAttachmentUpload(
        _ attachment: ComposerAttachmentItem,
        target: NewTaskFleetTarget,
        client: any GoatCoreNewTaskFleetClient
    ) {
        let attachmentId = attachment.id
        let generation = (uploadGenerations[attachmentId] ?? 0) &+ 1
        uploadGenerations[attachmentId] = generation
        attachmentUploadStates[attachmentId] = .uploading(progress: 0)

        let transportId = target.transportEnvironmentId
        let task = Task { @MainActor [weak self] in
            // The file leaves the phone as soon as it is attached, so the question comes before that.
            guard await self?.agreesToAIData(joins: true) == true else {
                guard let self, !Task.isCancelled, self.uploadGenerations[attachmentId] == generation else { return }
                self.attachmentUploadStates[attachmentId] = .failed(AppStoreComplianceL10n.uploadNeedsConsent(GoatL10n.activeLocale))
                return
            }
            do {
                let uploaded = try await client.uploadDraftAttachment(
                    transportEnvironmentId: transportId,
                    attachment: attachment
                ) { [weak self] fraction in
                    let clamped = min(max(fraction, 0), 1)
                    Task { @MainActor [weak self] in
                        guard let self, self.uploadGenerations[attachmentId] == generation else { return }
                        if case .uploading = self.attachmentUploadStates[attachmentId] {
                            self.attachmentUploadStates[attachmentId] = .uploading(progress: clamped)
                        }
                    }
                }
                guard let self else {
                    try? await client.deleteAttachmentUpload(
                        transportEnvironmentId: transportId,
                        attachmentId: uploaded.uploadedAttachmentId
                    )
                    return
                }
                guard !Task.isCancelled, self.uploadGenerations[attachmentId] == generation else {
                    self.scheduleDeleteUploadedAttachment(uploaded)
                    return
                }
                self.attachmentUploadStates[attachmentId] = .uploaded(uploaded)
            } catch is CancellationError {
                return
            } catch {
                guard let self, !Task.isCancelled, self.uploadGenerations[attachmentId] == generation else { return }
                let message = Self.resolvedErrorMessage(error, fallback: GoatL10n.sourceText("Upload failed. Tap to retry."))
                self.attachmentUploadStates[attachmentId] = .failed(message)
            }
        }
        uploadTaskBag.set(task, for: attachmentId)
    }

    /// Starts a new thread on a fleet machine via `GoatCoreNewTaskFleetClient.startFleetThread` (RN #6520).
    func sendToFleet(
        record: NewTaskDraftRecord,
        project: NewTaskProjectOption,
        config: ComposerConfiguration,
        trimmedText: String,
        target: NewTaskFleetTarget,
        fleetClient: any GoatCoreNewTaskFleetClient
    ) async -> GoatThreadRef? {
        var uploadedAttachments: [NewTaskUploadedAttachment] = []
        uploadedAttachments.reserveCapacity(record.attachments.count)
        for item in record.attachmentItems {
            guard case .uploaded(let uploaded) = attachmentUploadStates[item.id],
                  uploaded.transportEnvironmentId == target.transportEnvironmentId
            else { return nil }
            uploadedAttachments.append(uploaded)
        }

        let metadata = fleetCreationMetadata ?? makeFleetCreationMetadata()
        fleetCreationMetadata = metadata

        alert = nil
        isSubmitting = true

        let workspace = record.workspace
        let request = NewTaskFleetStartRequest(
            threadId: metadata.threadId,
            commandId: metadata.commandId,
            messageId: metadata.messageId,
            createdAt: metadata.createdAt,
            environmentId: project.environmentId,
            transportEnvironmentId: target.transportEnvironmentId,
            machineLabel: target.machineLabel,
            projectId: project.id,
            cwd: workspace.worktreePath ?? project.workspaceRoot,
            workspace: workspace,
            configuration: config,
            text: trimmedText,
            uploadedAttachments: uploadedAttachments
        )

        do {
            let ref = try await fleetClient.startFleetThread(request)
            isSubmitting = false
            fleetCreationMetadata = nil
            uploadTaskBag.cancelAll()
            attachmentUploadStates.removeAll()
            flow.store.remove(draftId)
            flow.store.flush()
            if !project.isScratch, project.id != newTaskNoProjectStartLocationID {
                let projectRef = NewTaskProjectRef(environmentId: project.environmentId, projectId: project.id)
                flow.store.setLastThreadProject(projectRef)
                flow.onRememberLastProject?(projectRef)
            }
            flow.store.setStickyConfiguration(NewTaskStoredConfiguration(config))
            syncFromStore()
            onOpenThread(ref)
            return ref
        } catch is CancellationError {
            isSubmitting = false
            return nil
        } catch let error as NewTaskFleetStartError {
            isSubmitting = false
            switch error {
            case .refused:
                fleetCreationMetadata = makeFleetCreationMetadata()
            case .unknownOutcome:
                break
            }
            alert = fleetFailureAlert(machine: target.machineLabel, error: error)
            return nil
        } catch {
            isSubmitting = false
            fleetCreationMetadata = makeFleetCreationMetadata()
            alert = fleetFailureAlert(machine: target.machineLabel, error: error)
            return nil
        }
    }

    /// Cancels in-flight uploads and deletes all uploaded server draft attachments when a draft is discarded (P1-7).
    public func cleanupUploadedAttachmentsOnDiscard() {
        uploadTaskBag.cancelAll()
        let uploadedItems = attachmentUploadStates.values.compactMap { state -> NewTaskUploadedAttachment? in
            if case .uploaded(let uploaded) = state { return uploaded }
            return nil
        }
        for id in Array(attachmentUploadStates.keys) {
            uploadGenerations[id] = (uploadGenerations[id] ?? 0) &+ 1
        }
        attachmentUploadStates.removeAll()
        for uploaded in uploadedItems {
            scheduleDeleteUploadedAttachment(uploaded)
        }
    }

    /// Deletes an unused pending draft upload on the paired host (`delete_attachment_upload`, PR #6872 `#6592`).
    func scheduleDeleteUploadedAttachment(_ uploaded: NewTaskUploadedAttachment) {
        guard let fleetClient else { return }
        let transportId = uploaded.transportEnvironmentId
        let uploadedId = uploaded.uploadedAttachmentId
        Task.detached(priority: .utility) {
            try? await fleetClient.deleteAttachmentUpload(
                transportEnvironmentId: transportId,
                attachmentId: uploadedId
            )
        }
    }

    private func makeFleetCreationMetadata() -> FleetCreationMetadata {
        FleetCreationMetadata(
            threadId: makeID(),
            commandId: makeID(),
            messageId: makeID(),
            createdAt: now()
        )
    }

    private func fleetFailureAlert(machine: String, error: any Error) -> NewTaskDraftAlert {
        NewTaskDraftAlert(
            title: GoatL10n.sourceText("Could not start the thread on \(machine)"),
            message: Self.resolvedErrorMessage(error, fallback: GoatL10n.sourceText("\(machine) did not answer. Try again."))
        )
    }
}
