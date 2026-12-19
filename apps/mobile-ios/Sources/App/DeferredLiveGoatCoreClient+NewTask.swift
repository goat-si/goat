import Foundation

/// Forwards `GoatCoreNewTaskClient` and `GoatCoreNewTaskFleetClient` through
/// `DeferredLiveGoatCoreClient` so post-cutover live clients receive all New Thread calls (L13-01).
extension DeferredLiveGoatCoreClient: GoatCoreNewTaskFleetClient {
    func loadNewTaskContext() async throws -> NewTaskContextSnapshot {
        try await resolveForPenPairing().loadNewTaskContext()
    }

    func openScratchLocation(environmentId: String) async throws -> NewTaskStartLocation {
        try await resolveForPenPairing().openScratchLocation(environmentId: environmentId)
    }

    func loadNewTaskBranches(
        environmentId: String,
        cwd: String,
        query: String,
        refKind: NewTaskRefKind,
        cursor: Int?,
        refresh: Bool
    ) async throws -> NewTaskBranchPage {
        try await resolveForPenPairing().loadNewTaskBranches(
            environmentId: environmentId,
            cwd: cwd,
            query: query,
            refKind: refKind,
            cursor: cursor,
            refresh: refresh
        )
    }

    func switchNewTaskBranch(environmentId: String, cwd: String, refName: String) async throws -> String? {
        try await resolveForPenPairing().switchNewTaskBranch(
            environmentId: environmentId,
            cwd: cwd,
            refName: refName
        )
    }

    func enqueueNewThread(_ request: NewTaskEnqueueRequest) async throws -> GoatThreadRef {
        try await resolveForPenPairing().enqueueNewThread(request)
    }

    func newThreadEnqueueStatus(messageId: String) async throws -> GoatThreadRef? {
        try await resolveForPenPairing().newThreadEnqueueStatus(messageId: messageId)
    }

    func pendingNewThreadCreations() async throws -> [NewTaskPendingCreation] {
        try await resolveForPenPairing().pendingNewThreadCreations()
    }

    /// Read from the client already resolved, never by resolving one.
    var servesPendingNewThreadCreations: Bool { resolvedClientIfReady()?.servesPendingNewThreadCreations ?? false }

    var projectsManagerClient: (any ProjectsManagerClient)? {
        resolvedClientIfReady()?.projectsManagerClient
    }

    /// Resolves `projectsManagerClient` strictly AFTER `CutoverGatedGoatCoreClient.ensureCutoverAllowed`
    /// has confirmed Keychain cutover completed. Never called from synchronous getters.
    func resolveProjectsManagerClientPostCutover() -> (any ProjectsManagerClient)? {
        resolveForPenPairing().projectsManagerClient
    }

    func fleetTarget(environmentId: String) -> NewTaskFleetTarget? {
        (resolvedClientIfReady() as? any GoatCoreNewTaskFleetClient)?.fleetTarget(environmentId: environmentId)
    }

    func uploadDraftAttachment(
        transportEnvironmentId: String,
        attachment: ComposerAttachmentItem,
        progress: @escaping @Sendable (Double) -> Void
    ) async throws -> NewTaskUploadedAttachment {
        guard let fleet = resolveForPenPairing() as? any GoatCoreNewTaskFleetClient else {
            throw GoatCoreError.coreBindingNotAttached(operation: "uploadDraftAttachment")
        }
        return try await fleet.uploadDraftAttachment(
            transportEnvironmentId: transportEnvironmentId,
            attachment: attachment,
            progress: progress
        )
    }

    func startFleetThread(_ request: NewTaskFleetStartRequest) async throws -> GoatThreadRef {
        guard let fleet = resolveForPenPairing() as? any GoatCoreNewTaskFleetClient else {
            throw GoatCoreError.coreBindingNotAttached(operation: "startFleetThread")
        }
        return try await fleet.startFleetThread(request)
    }

    func openFleetMachine(environmentId: String) async throws -> [NewTaskProjectOption] {
        guard let fleet = resolveForPenPairing() as? any GoatCoreNewTaskFleetClient else {
            throw GoatCoreError.coreBindingNotAttached(operation: "openFleetMachine")
        }
        return try await fleet.openFleetMachine(environmentId: environmentId)
    }
}
