import Foundation

/// Action closures produced by the Git lane (S10) so the Thread Chrome lane (`ThreadChromeDestinations.routed`)
/// can wire `.gitConfirm`, host Git runs, pull, and in-app `.pullRequest` navigation in one line without
/// coupling `Features/Workspace` to Git ViewModel internals (P7T2a-06, P7T1b-05).
@MainActor
public struct ThreadGitChromeActions {
    public let openChangeRequest: ((String) -> Bool)?
    public let pullBranch: (() -> Void)?
    public let runGitAction: ((ThreadGitStackedAction) -> Void)?
    public let confirmGitAction: ((ThreadGitStackedAction) -> Void)?
    public let mergeBack: ((ThreadMergeBackTarget) -> Void)?

    public init(
        openChangeRequest: ((String) -> Bool)?,
        pullBranch: (() -> Void)?,
        runGitAction: ((ThreadGitStackedAction) -> Void)?,
        confirmGitAction: ((ThreadGitStackedAction) -> Void)?,
        mergeBack: ((ThreadMergeBackTarget) -> Void)? = nil
    ) {
        self.openChangeRequest = openChangeRequest
        self.pullBranch = pullBranch
        self.runGitAction = runGitAction
        self.confirmGitAction = confirmGitAction
        self.mergeBack = mergeBack
    }
}

/// Pure bridge & menu-liveness helpers shared with the Thread Chrome lane (P7T2a-06, P7T1b-05).
public enum ThreadGitChromeBridge {
    /// Builds the thread-header Git actions backed by `GoatNavigator` and `GoatCoreClientProtocol`.
    /// Every route-backed action is `nil` until its destination is registered (`canDraw`), so no dead button appears.
    @MainActor
    public static func actions(
        for thread: GoatThreadRef,
        projectId: String?,
        navigator: GoatNavigator,
        client: any GoatCoreClientProtocol,
        feedbackStore: ThreadGitActionFeedbackStore = .shared,
        onStatusDidChange: (@MainActor () -> Void)? = nil,
        openExternalURL: (@MainActor (URL) -> Void)? = nil
    ) -> ThreadGitChromeActions {
        let confirmRoute = GoatRoute.gitConfirm(thread, confirmAction: .push)
        let confirmGitAction: ((ThreadGitStackedAction) -> Void)? = navigator.registry.canDraw(confirmRoute)
            ? { stacked in
                guard let confirm = stacked.confirmAction else { return }
                let target = GoatRoute.gitConfirm(thread, confirmAction: confirm)
                if navigator.registry.canDraw(target) {
                    navigator.navigate(target)
                }
            }
            : nil

        let trimmedProjectId = projectId?.trimmingCharacters(in: .whitespacesAndNewlines)
        let hasInAppPRPath = navigator.canOpen(.pullRequest)
            && trimmedProjectId.map { !$0.isEmpty } == true
        let openChangeRequest: ((String) -> Bool)?
        if hasInAppPRPath || openExternalURL != nil {
            openChangeRequest = { rawURL in
                guard let externalURL = ThreadGitPullRequestRouting.allowedExternalWebURL(rawURL) else {
                    return false
                }
                if let trimmedProjectId, !trimmedProjectId.isEmpty,
                   let route = PullRequestLinkParser.route(
                       fromURL: rawURL,
                       environmentId: thread.environmentId,
                       projectId: trimmedProjectId,
                       threadId: thread.threadId
                   ),
                   ThreadGitPullRequestRouting.canOpen(route: route, navigator: navigator) {
                    navigator.navigate(route)
                    return true
                }
                if let openExternalURL {
                    openExternalURL(externalURL)
                    return true
                }
                return false
            }
        } else {
            openChangeRequest = nil
        }

        let pullBranch: () -> Void = {
            let token = feedbackStore.beginRunning(label: GitL10n.pullingLatestChanges(), for: thread)
            Task { @MainActor in
                do {
                    let outcome = try await client.pullThreadGitBranch(thread: thread)
                    let title = outcome.summary.trimmingCharacters(in: .whitespacesAndNewlines)
                    feedbackStore.recordSuccess(
                        title: title.isEmpty ? GitL10n.pulledLatest() : title,
                        description: outcome.description,
                        prUrl: outcome.prURL,
                        for: thread,
                        actionToken: token
                    )
                    onStatusDidChange?()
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
        }

        let runGitAction: (ThreadGitStackedAction) -> Void = { stacked in
            let token = feedbackStore.beginRunning(
                label: ThreadGitActionFeedbackStore.runningLabel(for: stacked),
                for: thread
            )
            Task { @MainActor in
                do {
                    let outcome = try await client.runThreadGitAction(
                        thread: thread,
                        input: ThreadGitActionRequest(action: stacked),
                        onProgress: { event in
                            feedbackStore.applyProgressEvent(event, for: thread, actionToken: token)
                        }
                    )
                    let title = outcome.summary.trimmingCharacters(in: .whitespacesAndNewlines)
                    feedbackStore.recordSuccess(
                        title: title.isEmpty ? GitL10n.sourceControlUpdated() : title,
                        description: outcome.description,
                        prUrl: outcome.prURL,
                        for: thread,
                        actionToken: token
                    )
                    onStatusDidChange?()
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
        }

        let mergeBack: ((ThreadMergeBackTarget) -> Void)?
        if let opsClient = client as? any GoatThreadOpsControlClientProtocol {
            mergeBack = { target in
                let token = feedbackStore.beginRunning(label: GitL10n.mergingBackChanges(), for: thread)
                Task { @MainActor in
                    do {
                        let result = try await opsClient.mergeBackThread(
                            threadID: HostScopedThreadID.format(
                                environmentID: thread.environmentId,
                                threadID: thread.threadId
                            ),
                            targetThreadID: target.targetThreadID,
                            runID: target.runID
                        )
                        feedbackStore.recordSuccess(
                            title: result.accepted ? GitL10n.mergedBackToOriginThread() : GitL10n.mergeBackQueued(),
                            description: nil,
                            prUrl: nil,
                            for: thread,
                            actionToken: token
                        )
                        onStatusDidChange?()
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
            }
        } else {
            mergeBack = nil
        }

        return ThreadGitChromeActions(
            openChangeRequest: openChangeRequest,
            pullBranch: pullBranch,
            runGitAction: runGitAction,
            confirmGitAction: confirmGitAction,
            mergeBack: mergeBack
        )
    }

    /// Returns `true` iff at least one menu entry in the Git toolbar menu is enabled and wired (P7T1b-05).
    public static func hasActionableGitMenuEntry(
        isRepo: Bool,
        hasThread: Bool = true,
        quickActionDisabled: Bool,
        canOpenQuickAction: Bool,
        canOpenReview: Bool,
        canOpenGitOverview: Bool,
        mergeBackAvailable: Bool,
        canMergeBack: Bool
    ) -> Bool {
        if !quickActionDisabled && canOpenQuickAction { return true }
        if isRepo && hasThread && canOpenReview { return true }
        if hasThread && canOpenGitOverview { return true }
        if mergeBackAvailable && canMergeBack { return true }
        return false
    }
}
