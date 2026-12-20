import Foundation

extension NewTaskDraftViewModel {
    /// Starts or queues the new thread following RN `NewTaskDraftScreen.handleStart` guard order.
    @discardableResult
    public func send() async -> GoatThreadRef? {
        // Class 1: Silent returns (RN NewTaskDraftScreen.tsx:780-820).
        guard !draftId.isEmpty,
              let record = flow.store.record(draftId),
              let project = flow.project(for: record),
              !isCloneBlocking,
              !isInteractionLocked
        else { return nil }

        // Live operate-scope check at send time (RN :790-798, plan R1-3).
        if isEnvironmentConnected && !canOperate {
            return nil
        }

        let trimmedText = record.text.trimmingCharacters(in: .whitespacesAndNewlines)
        let workspace = record.workspace
        guard attachmentUploadBlockReason == nil,
              let config = configuration,
              (!trimmedText.isEmpty || !record.attachments.isEmpty),
              !isSubmitting,
              !(workspace.mode == .worktree && (workspace.branch == nil || !project.isGitRepository))
        else { return nil }

        // Class 2: Alerts in RN order (RN NewTaskDraftScreen.tsx:821-846).
        if isEnvironmentConnected, let reason = unavailableModelReason {
            alert = NewTaskDraftAlert(title: reason.alertTitle, message: reason.alertMessage)
            return nil
        }
        if record.attachments.count > maxAttachments {
            alert = NewTaskDraftAlert(
                title: "Too many attachments",
                message: "Remove attachments until there are at most \(maxAttachments)."
            )
            return nil
        }

        // Fleet path (RN #6520, NewTaskDraftScreen.tsx:874-876, 938-989).
        if let target = fleetTarget, let fleetClient {
            return await sendToFleet(
                record: record,
                project: project,
                config: config,
                trimmedText: trimmedText,
                target: target,
                fleetClient: fleetClient
            )
        }

        // Normal paired-host outbox path (RN NewTaskDraftScreen.tsx:878-936, plan R1-1 / R2-1).
        return await sendToOutbox(
            record: record,
            project: project,
            config: config,
            trimmedText: trimmedText
        )
    }

    private func sendToOutbox(
        record: NewTaskDraftRecord,
        project: NewTaskProjectOption,
        config: ComposerConfiguration,
        trimmedText: String
    ) async -> GoatThreadRef? {
        alert = nil
        isSubmitting = true
        // An earlier attempt whose answer was lost is settled first (plan R2-1). If the outbox committed it, that
        // message is done: the draft drops it and keeps newer edits, which go out under new ids. If the outbox cannot
        // say, nothing is sent, so the same message id is never bound to different text.
        var record = record
        if let previous = record.pendingSubmission {
            do {
                let committed = try await flow.client.newThreadEnqueueStatus(messageId: previous.messageId)
                // Read the draft again: it may have changed while the outbox answered.
                guard let latest = flow.store.record(draftId) else {
                    isSubmitting = false
                    return nil
                }
                record = latest
                if let committed {
                    let unchanged = previous.isUnchanged(in: record)
                    guard flow.store.completeSubmission(draftId, messageId: previous.messageId) else {
                        // The finished message could not be cleared; sending again would reuse its id.
                        isSubmitting = false
                        alert = NewTaskDraftAlert(
                            title: "Could not queue task",
                            message: flow.store.lastWriteError ?? "The task could not be saved to the outbox."
                        )
                        return nil
                    }
                    syncFromStore()
                    if unchanged {
                        isSubmitting = false
                        onOpenThread(committed)
                        return committed
                    }
                    guard let current = flow.store.record(draftId) else {
                        isSubmitting = false
                        return nil
                    }
                    record = current
                }
            } catch {
                isSubmitting = false
                alert = NewTaskDraftAlert(
                    title: "Could not queue task",
                    message: Self.resolvedErrorMessage(error, fallback: "The task could not be saved to the outbox.")
                )
                return nil
            }
        }
        let existing = record.pendingSubmission
        let threadId = existing?.threadId ?? makeID()
        let commandId = existing?.commandId ?? makeID()
        let messageId = existing?.messageId ?? makeID()
        let createdAt = existing?.createdAt ?? now()

        let pending: NewTaskPendingSubmission
        do {
            pending = try flow.store.beginSubmission(
                draftId,
                threadId: threadId,
                commandId: commandId,
                messageId: messageId,
                createdAt: createdAt
            )
        } catch {
            isSubmitting = false
            alert = NewTaskDraftAlert(
                title: "Could not queue task",
                message: Self.resolvedErrorMessage(error, fallback: "The task could not be saved to the outbox.")
            )
            return nil
        }

        let workspace = record.workspace
        let currentCheckoutBranch: String? = (isEnvironmentConnected && workspace.mode == .local && workspace.worktreePath == nil)
            ? workspace.branch?.name
            : nil

        let request = NewTaskEnqueueRequest(
            threadId: pending.threadId,
            commandId: pending.commandId,
            messageId: pending.messageId,
            createdAt: pending.createdAt,
            environmentId: project.environmentId,
            projectId: project.id,
            cwd: workspace.worktreePath ?? project.workspaceRoot,
            workspace: workspace,
            currentCheckoutBranch: currentCheckoutBranch,
            configuration: config,
            text: record.text.trimmingCharacters(in: .whitespacesAndNewlines),
            attachments: record.attachmentItems
        )

        do {
            let ref = try await flow.client.enqueueNewThread(request)
            isSubmitting = false
            flow.store.completeSubmission(draftId, messageId: pending.messageId)
            if !project.isScratch, project.id != newTaskNoProjectStartLocationID {
                let projectRef = NewTaskProjectRef(environmentId: project.environmentId, projectId: project.id)
                flow.store.setLastThreadProject(projectRef)
                flow.onRememberLastProject?(projectRef)
            }
            flow.store.setStickyConfiguration(NewTaskStoredConfiguration(config))
            syncFromStore()
            onOpenThread(ref)
            return ref
        } catch {
            isSubmitting = false
            alert = NewTaskDraftAlert(
                title: "Could not queue task",
                message: Self.resolvedErrorMessage(error, fallback: "The task could not be saved to the outbox.")
            )
            return nil
        }
    }

    static func resolvedErrorMessage(_ error: any Error, fallback: String) -> String {
        if let localized = error as? any LocalizedError {
            let trimmed = (localized.errorDescription ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            return trimmed.isEmpty ? fallback : trimmed
        }
        let trimmed = error.localizedDescription.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? fallback : trimmed
    }
}
