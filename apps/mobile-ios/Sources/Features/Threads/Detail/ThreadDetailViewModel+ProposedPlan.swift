import Foundation

/// Actionable `ProposedPlanCard` detection and Approve / Revise / Save-to-workspace actions (S2-14).
@MainActor
extension ThreadDetailViewModel {
    /// The latest pending proposed plan in this thread when the turn is settled, or nil if none/superseded.
    public var actionableProposedPlan: ThreadProposedPlanCard? {
        let isSettled = !isStreamingActive && runState.phase == .idle
        return ThreadProposedPlanDetector.actionableProposedPlan(in: messages, isRunSettled: isSettled)
    }

    public var hasActionableProposedPlan: Bool {
        actionableProposedPlan != nil
    }

    func syncActionableProposedPlanBridge() {
        threadSessionBridge.setActionableProposedPlan(
            hasActionableProposedPlan,
            environmentID: sessionEnvironmentKey,
            threadID: sessionRawThreadID
        )
    }

    /// Approves the proposed plan, switches out of Plan mode to Build/Default if needed, and dispatches
    /// execution to the host.
    @discardableResult
    public func approveProposedPlan(_ plan: ThreadProposedPlanCard) async -> Bool {
        guard await agreesToAIData(in: aiDataFeedScope) else { return false }
        guard !isDecisionBusy(plan.planID) else { return false }
        requestKeyboardDismissal()
        sendErrorMessage = nil
        inFlightDecisionIDs.insert(plan.planID)
        defer { inFlightDecisionIDs.remove(plan.planID) }

        var nextConfig = composerConfig
        if nextConfig.interactionMode == .plan {
            nextConfig.interactionMode = .build
            await updateComposerConfiguration(nextConfig)
            // Another model can be picked while the computer switches the mode. The mode is read after the answer.
            guard await agreesToAIData(in: aiDataFeedScope) else { return false }
            guard composerConfig.interactionMode == .build,
                  confirmedComposerConfig.interactionMode == .build else {
                let failureDetail = sendErrorMessage?.trimmingCharacters(in: .whitespacesAndNewlines)
                sendErrorMessage = nil
                let message = (failureDetail?.isEmpty == false)
                    ? failureDetail!
                    : GoatL10n.sourceText("The host kept this thread in Plan mode. Switch to Build and try again.")
                sessionActionAlert = ComposerAlert(
                    title: GoatL10n.sourceText("Could not switch out of Plan mode"),
                    message: message
                )
                return false
            }
            nextConfig = composerConfig
        }

        do {
            let result = try await client.dispatchMessage(
                threadID: actionThreadID,
                text: "Proceed with the proposed plan.",
                attachments: [],
                configuration: nextConfig,
                dispatchMode: .auto
            )
            holdPlanAnswer(result.message, planID: plan.planID, status: .approved)
            settledProposedPlanStatusByID[plan.planID] = .approved
            patchProposedPlanStatus(planID: plan.planID, status: .approved)
            syncActionableProposedPlanBridge()
            await refreshSilently()
            return true
        } catch {
            sessionActionAlert = ComposerAlert(
                title: GoatL10n.sourceText("Could not approve plan"),
                message: error.localizedDescription
            )
            return false
        }
    }

    /// Rejects or requests revisions to the proposed plan with user feedback.
    @discardableResult
    public func rejectOrReviseProposedPlan(_ plan: ThreadProposedPlanCard, feedback: String) async -> Bool {
        guard !isDecisionBusy(plan.planID) else { return false }
        let trimmed = feedback.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            sessionActionAlert = ComposerAlert(
                title: GoatL10n.sourceText("Revision feedback required"),
                message: GoatL10n.sourceText("Describe what you want changed in the plan.")
            )
            return false
        }
        guard ComposerSecretState.shared.allowsText(trimmed, in: SecretAnswerText.scope(plan.planID, in: "plan")),
              await agreesToAIData(in: SecretAnswerText.scope(plan.planID, in: "plan")) else { return false }
        requestKeyboardDismissal()
        sendErrorMessage = nil
        inFlightDecisionIDs.insert(plan.planID)
        defer { inFlightDecisionIDs.remove(plan.planID) }

        do {
            let result = try await client.dispatchMessage(
                threadID: actionThreadID,
                text: "Please revise the proposed plan:\n\n\(trimmed)",
                attachments: [],
                configuration: composerConfig,
                dispatchMode: .auto
            )
            holdPlanAnswer(result.message, planID: plan.planID, status: .revised)
            settledProposedPlanStatusByID[plan.planID] = .revised
            patchProposedPlanStatus(planID: plan.planID, status: .revised)
            syncActionableProposedPlanBridge()
            await refreshSilently()
            return true
        } catch {
            sessionActionAlert = ComposerAlert(
                title: GoatL10n.sourceText("Could not send plan revision"),
                message: error.localizedDescription
            )
            return false
        }
    }

    /// Saves the proposed plan markdown to a workspace-relative path via `workspace_write_file`
    /// (RN `ProposedPlanCard.tsx:31-51`).
    @discardableResult
    public func saveProposedPlanToWorkspace(
        _ plan: ThreadProposedPlanCard,
        relativePath: String
    ) async -> String? {
        let trimmedPath = relativePath.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedPath.isEmpty else {
            sessionActionAlert = ComposerAlert(title: GoatL10n.sourceText("Enter a workspace path"), message: "")
            return nil
        }
        guard case .loaded(let detail) = loadState,
              let cwd = detail.workspaceRoot?.trimmingCharacters(in: .whitespacesAndNewlines),
              !cwd.isEmpty else {
            sessionActionAlert = ComposerAlert(
                title: GoatL10n.sourceText("Could not save plan"),
                message: GoatL10n.sourceText("This thread has no workspace directory.")
            )
            return nil
        }
        guard let workspaceOps = client as? any GoatGitAndWorkspaceOpsClientProtocol else {
            sessionActionAlert = ComposerAlert(
                title: GoatL10n.sourceText("Could not save plan"),
                message: GoatL10n.sourceText("Saving files is unavailable on this host.")
            )
            return nil
        }
        let saveKey = "save-plan-\(plan.planID)"
        guard !isDecisionBusy(saveKey) else { return nil }
        inFlightDecisionIDs.insert(saveKey)
        defer { inFlightDecisionIDs.remove(saveKey) }

        let contents = ThreadProposedPlanText.trimTrailingWhitespaceAndNewlines(plan.markdown) + "\n"
        let resolvedEnvID = (machineID?.trimmingCharacters(in: .whitespacesAndNewlines)).flatMap { $0.isEmpty ? nil : $0 }
            ?? (detail.summary.machineID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? nil : detail.summary.machineID)
        do {
            let written = try await workspaceOps.writeWorkspaceFile(
                environmentID: resolvedEnvID,
                cwd: cwd,
                threadID: threadID,
                relativePath: trimmedPath,
                contents: contents,
                expectedVersion: nil,
                textFormat: nil
            )
            sessionActionAlert = ComposerAlert(
                title: GoatL10n.sourceText("Plan saved to workspace"),
                message: written.relativePath
            )
            return written.relativePath
        } catch {
            sessionActionAlert = ComposerAlert(
                title: GoatL10n.sourceText("Could not save plan"),
                message: error.localizedDescription
            )
            return nil
        }
    }

    func patchProposedPlanStatus(planID: String, status: ThreadProposedPlanStatus) {
        guard case .loaded(let existing) = loadState else { return }
        let updatedMessages = existing.messages.map { msg -> ThreadMessageItem in
            guard let plan = msg.proposedPlan, plan.planID == planID else { return msg }
            return msg.replacing(proposedPlan: plan.withStatus(status))
        }
        loadState = .loaded(
            existing.replacing(
                messages: updatedMessages,
                activeModelLabel: existing.activeModelLabel,
                composerConfig: composerConfig,
                outboxEntries: outboxEntries,
                isStreamingActive: existing.isStreamingActive,
                runState: existing.runState
            )
        )
    }
}
