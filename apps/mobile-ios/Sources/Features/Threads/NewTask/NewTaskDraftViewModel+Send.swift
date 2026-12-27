import Foundation

extension NewTaskDraftViewModel {
    var secretScope: String { "draft-task:\(draftId)" }

    /// Starts or queues the new thread following RN `NewTaskDraftScreen.handleStart` guard order.
    @discardableResult
    public func send() async -> GoatThreadRef? {
        guard await finishDraftSetup(), await agreesToAIData() else { return nil }
        flow.applyProjectWorkspaceDefault(draftId)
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
                title: GoatL10n.sourceText("Too many attachments"),
                message: GoatL10n.sourceText("Remove attachments until there are at most \(maxAttachments).")
            )
            return nil
        }

        guard ComposerSecretState.shared.allowsText(trimmedText, in: secretScope) else { return nil }

        // Fleet path (RN #6520, NewTaskDraftScreen.tsx:874-876, 938-989).
        if let target = fleetTarget, let fleetClient {
            if let link = flow.activePullRequest(for: record) {
                alert = NewTaskDraftAlert(
                    title: GoatL10n.sourceText("Could not check out PR #\(link.number)"),
                    message: GoatL10n.sourceText("\(target.machineLabel) can only check out a pull request from one of its threads. Choose a branch or another machine.")
                )
                return nil
            }
            var record = record
            record.workspace = flow.plainWorkspace(for: record)
            let ref = await sendToFleet(
                record: record,
                project: project,
                config: config,
                trimmedText: trimmedText,
                target: target,
                fleetClient: fleetClient
            )
            if ref != nil { flow.forgetIncomingShare(draftId: draftId) }
            return ref
        }

        // Normal paired-host outbox path (RN NewTaskDraftScreen.tsx:878-936, plan R1-1 / R2-1).
        let ref = await sendToOutbox(
            record: record,
            project: project,
            config: config,
            trimmedText: trimmedText
        )
        if ref != nil { flow.forgetIncomingShare(draftId: draftId) }
        return ref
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
                var committed = try await flow.client.newThreadEnqueueStatus(messageId: previous.messageId)
                if committed == nil { committed = try await repeatedStart(previous, environmentID: project.environmentId) }
                // Read the draft again: it may have changed while the outbox answered.
                guard let latest = flow.store.record(draftId) else {
                    isSubmitting = false
                    return nil
                }
                record = latest
                if let committed {
                    let unchanged = previous.isUnchanged(in: record)
                    if unchanged, previous.hasOtherSettings(than: record) {
                        // The thread has the settings of the first tap. Deleting the draft would drop the new ones unseen.
                        flow.store.abandonSubmission(draftId, messageId: previous.messageId)
                        syncFromStore()
                        isSubmitting = false
                        alert = NewTaskDraftAlert(
                            title: GoatL10n.sourceText("This task was already sent", ko: "이미 보낸 작업입니다"),
                            message: GoatL10n.sourceText(
                                "It uses the settings from before your last change. Send again to start another one with the new settings.",
                                ko: "마지막으로 변경하기 전 설정으로 시작됩니다. 새 설정으로 하나 더 시작하려면 다시 보내세요."
                            )
                        )
                        return nil
                    }
                    guard flow.store.completeSubmission(draftId, messageId: previous.messageId) else {
                        // The finished message could not be cleared; sending again would reuse its id.
                        isSubmitting = false
                        alert = NewTaskDraftAlert(
                            title: GoatL10n.sourceText("Could not queue task"),
                            message: flow.store.lastWriteError ?? GoatL10n.sourceText("The task could not be saved to the outbox.")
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
                    title: GoatL10n.sourceText("Could not queue task"),
                    message: Self.resolvedErrorMessage(error, fallback: GoatL10n.sourceText("The task could not be saved to the outbox."))
                )
                return nil
            }
        }
        // The checkout comes before the submission is recorded, so a refused one leaves a plain draft.
        guard let workspace = await launchWorkspace(for: record, project: project), let latest = flow.store.record(draftId) else {
            isSubmitting = false
            return nil
        }
        record = latest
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
                title: GoatL10n.sourceText("Could not queue task"),
                message: Self.resolvedErrorMessage(error, fallback: GoatL10n.sourceText("The task could not be saved to the outbox."))
            )
            return nil
        }
        flow.rememberCheckout(workspace, messageId: pending.messageId, draftId: draftId)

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
            let ref = try await start(request)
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
            if error is NewTaskStartRefused {
                flow.store.abandonSubmission(draftId, messageId: pending.messageId)
                syncFromStore()
            }
            isSubmitting = false
            alert = NewTaskDraftAlert(
                title: GoatL10n.sourceText("Could not queue task"),
                message: Self.resolvedErrorMessage(error, fallback: GoatL10n.sourceText("The task could not be saved to the outbox."))
            )
            return nil
        }
    }

    private func start(_ request: NewTaskEnqueueRequest) async throws -> GoatThreadRef {
        guard let replay = flow.client as? any NewTaskStartReplayClient else { return try await flow.client.enqueueNewThread(request) }
        let store = flow.store, draftId = draftId
        return try await replay.enqueueNewThread(request) { params in
            try store.recordStart(draftId, messageId: request.messageId, params: params, environmentID: request.environmentId)
        }
    }

    /// Settles a start whose answer was lost by sending exactly that request again. Nil when nothing was sent, or when the
    /// computer refused it: then the draft goes out as a new request. So does a draft that was moved to another computer or
    /// project since, because the saved request names the folder, project and files of the first one. A request with a key
    /// is repeated only while the draft still shows it.
    private func repeatedStart(_ previous: NewTaskPendingSubmission, environmentID: String) async throws -> GoatThreadRef? {
        guard previous.startEnvironmentID != nil, let replay = flow.client as? any NewTaskStartReplayClient else { return nil }
        let hidesKey = previous.submittedText.map(ComposerSecretScanner.containsSecret) == true
            && previous.submittedText != flow.store.record(draftId)?.text
        guard previous.startParams != nil, !hidesKey, previous.startEnvironmentID == environmentID, previous.submittedSettings?.projectId == flow.store.record(draftId)?.projectId else {
            flow.store.abandonSubmission(draftId, messageId: previous.messageId)
            return nil
        }
        do {
            return try await replay.replayNewThread(previous, environmentID: environmentID)
        } catch is NewTaskStartRefused {
            flow.store.abandonSubmission(draftId, messageId: previous.messageId)
            return nil
        }
    }

    /// Waits for shared files, pasted images and an unfinished pull request lookup, with the draft locked so a second tap
    /// starts nothing.
    private func finishDraftSetup() async -> Bool {
        guard !isInteractionLocked else { return false }
        guard flow.isSettingUp(draftId) else { return true }
        isSubmitting = true
        defer { isSubmitting = false }
        let before = flow.store.record(draftId)
        await flow.finishAttaching(draftId: draftId)
        if let after = flow.store.record(draftId), after.environmentId != before?.environmentId {
            // The default machine opened after the tap, so the person has not seen where this starts.
            let message = isScratchDraft
                ? GoatL10n.sourceText("It now starts with no project on \(resolvedMachineLabel). Send again to start it there.")
                : GoatL10n.sourceText("It now starts in \(resolvedProjectLabel) on \(resolvedMachineLabel). Send again to start it there.")
            alert = NewTaskDraftAlert(
                title: GoatL10n.sourceText("This task moved"), message: message
            )
            return false
        }
        let number = flow.pullRequestLinks[draftId]?.number
        guard await flow.finishPullRequestLookup(draftId: draftId) else {
            alert = NewTaskDraftAlert(
                title: number.map { GoatL10n.sourceText("Could not load PR #\($0)") } ?? GoatL10n.sourceText("Could not load the pull request"),
                message: flow.isPullRequestPending(draftId)
                    ? GoatL10n.sourceText("Reconnect the machine and send again. Your message is still in this draft.")
                    : GoatL10n.sourceText("Your message is still in this draft. Send again to start from your default branch.")
            )
            return false
        }
        return true
    }

    /// The workspace the thread starts in. A pull request draft checks its head out into a worktree first (RN
    /// `threadOutboxDelivery.ts:568-598`); nil means it could not, and the draft stays.
    private func launchWorkspace(for record: NewTaskDraftRecord, project: NewTaskProjectOption) async -> NewTaskWorkspaceSelection? {
        guard let link = flow.activePullRequest(for: record), let url = link.url else { return flow.plainWorkspace(for: record) }
        if let prepared = link.prepared, prepared.messageId == record.pendingSubmission?.messageId {
            return Self.checkedOut(branch: prepared.branch, path: prepared.worktreePath)
        }
        func refuse(_ message: String) -> NewTaskWorkspaceSelection? {
            alert = NewTaskDraftAlert(title: GoatL10n.sourceText("Could not check out PR #\(link.number)"), message: message)
            return nil
        }
        guard isEnvironmentConnected else {
            return refuse(GoatL10n.sourceText("Reconnect the machine and send again. Your message is still in this draft."))
        }
        guard let ops = flow.client as? any GoatGitAndWorkspaceOpsClientProtocol else {
            return refuse(GoatL10n.sourceText("This machine cannot check out pull requests."))
        }
        let outcome: GitPreparePullRequestThreadOutcome
        do {
            outcome = try await ops.preparePullRequestThread(
                environmentID: project.environmentId, cwd: project.workspaceRoot, reference: url, mode: .worktree, threadID: nil
            )
        } catch {
            return refuse(Self.resolvedErrorMessage(error, fallback: GoatL10n.sourceText("The pull request could not be checked out.")))
        }
        // Nothing starts for a draft that was discarded or pointed elsewhere while the host worked.
        guard let current = flow.store.record(draftId), flow.activePullRequest(for: current) == link else { return nil }
        guard outcome.isOnPullRequestHead,
              let path = outcome.worktreePath?.trimmingCharacters(in: .whitespacesAndNewlines), !path.isEmpty else {
            return refuse(GoatL10n.sourceText("The PR worktree could not advance to the latest commit. Your message is still in this draft."))
        }
        return Self.checkedOut(branch: outcome.branch, path: path)
    }

    private static func checkedOut(branch: String, path: String) -> NewTaskWorkspaceSelection {
        NewTaskWorkspaceSelection(
            mode: .local, branch: NewTaskBranchRef(name: branch, current: true, worktreePath: path), worktreePath: path
        )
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
