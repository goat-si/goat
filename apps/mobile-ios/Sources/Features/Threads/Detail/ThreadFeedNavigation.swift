import Foundation

/// Where the feed's links go. Each returns nil when neither the caller nor the app's navigator can open the
/// destination, and the control is then drawn without a tap.
enum ThreadFeedNavigation {
    /// Loads workspace images and video for the media viewer, or nil while the client cannot serve them (P5B1-04).
    @MainActor
    static func workspaceMediaLoader(
        client: any GoatCoreClientProtocol, threadID: String
    ) -> (@MainActor @Sendable (String) async throws -> URL)? {
        guard client.canLoadWorkspaceMedia else { return nil }
        return { path in try await client.loadWorkspaceMedia(threadID: threadID, path: path) }
    }

    @MainActor
    static func openFile(
        navigator: GoatNavigator?, thread: GoatThreadRef, workspaceRoot: String? = nil, client: (any GoatCoreClientProtocol)? = nil
    ) -> (@MainActor @Sendable (String, Int?) -> Void)? {
        guard let navigator, navigator.canOpen(.threadFile) else { return nil }
        let threadID = HostScopedThreadID.parse(thread.threadId) == nil && !thread.environmentId.isEmpty
            ? HostScopedThreadID.format(environmentID: thread.environmentId, threadID: thread.threadId) : thread.threadId
        return { path, line in
            let show: @MainActor @Sendable (String) -> Void = { path in _ = navigator.navigate(.threadFile(GoatFilesContext(thread), path: path, line: line)) }
            guard let client else { return show(path) }
            ThreadFileLinkOpener.open(
                path, root: workspaceRoot,
                search: { try await client.searchFiles(threadID: threadID, query: $0, limit: ThreadFileLinkLookup.limit) },
                show: show
            )
        }
    }

    /// A child agent's row or `goat-thread://v1/<id>` link opens its thread on its owning machine across the fleet
    /// (RN `useOpenLinkedThread` + `resolveMobileThreadLink`, `thread-work-log.tsx:1297-1309`). Fails closed on ambiguity.
    @MainActor
    static func openThread(
        caller: (@MainActor @Sendable (String) -> Void)?,
        navigator: GoatNavigator?,
        environmentID: String,
        currentThreadID: String = "",
        resolveLinkedThread: (@MainActor @Sendable (_ threadID: String, _ currentEnvironmentID: String, _ currentThreadID: String) -> WorkspaceViewModel.LinkedThreadResolution)? = nil,
        onAmbiguous: (@MainActor @Sendable () -> Void)? = nil
    ) -> (@MainActor @Sendable (String) -> Void)? {
        if let caller { return caller }
        guard let navigator, navigator.canOpen(.thread) else { return nil }
        return { threadID in
            if let resolveLinkedThread {
                switch resolveLinkedThread(threadID, environmentID, currentThreadID) {
                case .resolved(let ref):
                    navigator.openLinkedThread(ref)
                case .ambiguous:
                    onAmbiguous?()
                }
            } else {
                // Shell hook (S1, P15B-01): back to the thread below instead of a duplicate card (RN `useOpenLinkedThread`).
                navigator.openLinkedThread(GoatThreadRef(environmentId: environmentID, threadId: threadID))
            }
        }
    }

    /// The diff stat pushes the thread's review (RN `TurnDiffStat.tsx:17-20`, `ThreadFeed.tsx:159-168`, U3-23).
    @MainActor
    static func openTurnDiff(
        caller: ((ThreadFeedCheckpoint) -> Void)?, navigator: GoatNavigator?, thread: GoatThreadRef
    ) -> ((ThreadFeedCheckpoint) -> Void)? {
        if let caller { return caller }
        guard let navigator, navigator.canOpen(.threadReview) else { return nil }
        // RN selects the checkpoint's review section, then opens the review (ThreadFeed.tsx:159-170). Without a turn count
        // the run names the section, and with neither an earlier selection is cleared.
        return { checkpoint in
            ThreadReviewSelection.shared.select(sectionID: checkpoint.turnCount.map { "turn:\($0)" } ?? (checkpoint.runID.isEmpty ? nil : "run:\(checkpoint.runID)"), for: thread)
            _ = navigator.navigate(.threadReview(thread))
        }
    }

    /// A turn's artifact chip pushes the viewer with RN's params (`TurnArtifactChip.tsx:20-23`): the environment, the machine
    /// label ("Machine" when unknown), the artifact and its version. With no environment the viewer cannot open, so no chip
    /// shows (P7T1b-01).
    @MainActor
    static func openArtifact(
        caller: ((GoatTurnArtifactItem) -> Void)?, navigator: GoatNavigator?, environmentID: String?, machineLabel: String?
    ) -> ((GoatTurnArtifactItem) -> Void)? {
        if let caller { return caller }
        guard let navigator, navigator.canOpen(.artifactViewer), let environmentID, !environmentID.isEmpty else { return nil }
        let label = machineLabel?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty ?? "Machine"
        return { item in
            guard let artifactID = item.artifactId else { return }
            var params = ["environmentId": environmentID, "machineLabel": label, "artifactId": artifactID]
            if let version = item.version { params["version"] = String(version) }
            _ = navigator.navigate(.artifactViewer(GoatRouteParams(params)))
        }
    }
}

private extension String {
    var nilIfEmpty: String? { isEmpty ? nil : self }
}
