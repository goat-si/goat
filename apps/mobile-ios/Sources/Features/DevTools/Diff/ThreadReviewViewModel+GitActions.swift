import Foundation

/// The Git controls of the review: merge back and the quick action.
extension ThreadReviewViewModel {
    // MARK: - Git Quick Action

    /// Reports an OS `openURL` refusal or unopenable PR URL using RN's exact alert copy
    /// (`GitOverviewSheet.tsx:179-181`, `P17B-09`).
    public func reportOpenPRFailed() {
        let terminology = ThreadGitActionsLogic.changeRequestTerminology(for: gitStatus)
        alertTitle = GoatL10n.sourceText("Unable to open \(terminology.shortLabel)")
        alertMessage = GoatL10n.sourceText("The \(terminology.singular) could not be opened.")
        isAlertPresented = true
    }

    public func runMergeBack() async {
        guard canMergeBack,
              let target = mergeBackTarget,
              let opsClient = client as? any GoatThreadOpsControlClientProtocol else { return }
        isRunningGitAction = true
        let token = feedbackStore.beginRunning(label: GoatL10n.sourceText("Merging back changes"), for: thread)
        defer { isRunningGitAction = false }
        do {
            let result = try await opsClient.mergeBackThread(
                threadID: scopedThreadID,
                targetThreadID: target.targetThreadID,
                runID: target.runID
            )
            feedbackStore.recordSuccess(
                title: result.accepted ? GoatL10n.sourceText("Merged back to origin thread") : GoatL10n.sourceText("Merge back queued"),
                description: nil,
                prUrl: nil,
                for: thread,
                actionToken: token
            )
            await fetchSnapshot()
        } catch is CancellationError {
            feedbackStore.dismissIfCurrent(for: thread, actionToken: token)
        } catch {
            feedbackStore.recordFailure(
                title: ThreadGitActionFeedbackStore.defaultFailureTitle,
                description: error.localizedDescription,
                for: thread,
                actionToken: token
            )
        }
    }

    public func runQuickGitAction(
        navigator: GoatNavigator?,
        openExternalURL: (@MainActor (URL) -> Void)? = nil
    ) async {
        let quick = quickGitAction
        guard !quick.disabled else { return }

        switch quick.kind {
        case .showHint:
            return
        case .openPR:
            let canOpenInApp = ThreadGitPullRequestRouting.canOpen(route: openPullRequestRoute, navigator: navigator)
            switch openPullRequestDestination(canOpenInApp: canOpenInApp) {
            case .inApp(let route):
                navigator?.navigate(route)
            case .externalBrowser(let url):
                if let openExternalURL { openExternalURL(url) } else { reportOpenPRFailed() }
            case nil:
                reportOpenPRFailed()
            }
        case .runPull:
            guard gitStatus?.capabilities.canWriteSourceControl == true else {
                feedbackStore.recordFailure(
                    title: ThreadGitActionFeedbackStore.defaultFailureTitle,
                    description: ThreadGitActionsLogic.readOnlySourceControlReason, for: thread
                )
                return
            }
            guard gitStatus?.capabilities.gitPullSupported == true else {
                feedbackStore.recordFailure(
                    title: ThreadGitActionFeedbackStore.defaultFailureTitle,
                    description: ThreadGitActionsLogic.pullUnavailableHint, for: thread
                )
                return
            }
            isRunningGitAction = true
            defer { isRunningGitAction = false }
            if let outcome = await feedbackStore.runTrackedPull(client: client, thread: thread) {
                gitStatus = outcome.updatedStatus
            }
        case .runAction:
            guard let action = quick.action else { return }
            let isDefault = gitStatus?.isDefaultRef ?? false
            if ThreadGitActionsLogic.requiresDefaultBranchConfirmation(action: action, isDefaultBranch: isDefault),
               let confirmAction = action.confirmAction {
                if let navigator, navigator.canOpen(.gitConfirm) {
                    navigator.navigate(.gitConfirm(thread, confirmAction: confirmAction))
                }
                return
            }
            isRunningGitAction = true
            defer { isRunningGitAction = false }
            if let outcome = await feedbackStore.runTrackedAction(
                client: client,
                thread: thread,
                input: ThreadGitActionRequest(action: action)
            ) {
                gitStatus = outcome.updatedStatus
            }
        }
    }
}
