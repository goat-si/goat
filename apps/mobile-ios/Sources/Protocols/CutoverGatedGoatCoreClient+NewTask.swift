import Foundation

/// Forwards `GoatCoreNewTaskClient` and `GoatCoreNewTaskFleetClient` through
/// `CutoverGatedGoatCoreClient` while enforcing `BootstrapCutoverGate` before every live operation (L13-01).
extension CutoverGatedGoatCoreClient: GoatCoreNewTaskFleetClient {
    public func loadNewTaskContext() async throws -> NewTaskContextSnapshot {
        try await ensureCutoverAllowed(operation: "loadNewTaskContext")
        return try await underlying.loadNewTaskContext()
    }

    public func openScratchLocation(environmentId: String) async throws -> NewTaskStartLocation {
        try await ensureCutoverAllowed(operation: "openScratchLocation")
        return try await underlying.openScratchLocation(environmentId: environmentId)
    }

    public func loadNewTaskBranches(
        environmentId: String,
        cwd: String,
        query: String,
        refKind: NewTaskRefKind,
        cursor: Int?,
        refresh: Bool
    ) async throws -> NewTaskBranchPage {
        try await ensureCutoverAllowed(operation: "loadNewTaskBranches")
        return try await underlying.loadNewTaskBranches(
            environmentId: environmentId,
            cwd: cwd,
            query: query,
            refKind: refKind,
            cursor: cursor,
            refresh: refresh
        )
    }

    public func switchNewTaskBranch(environmentId: String, cwd: String, refName: String) async throws -> String? {
        try await ensureCutoverAllowed(operation: "switchNewTaskBranch")
        return try await underlying.switchNewTaskBranch(environmentId: environmentId, cwd: cwd, refName: refName)
    }

    public func enqueueNewThread(_ request: NewTaskEnqueueRequest) async throws -> GoatThreadRef {
        try await ensureCutoverAllowed(operation: "enqueueNewThread")
        return try await underlying.enqueueNewThread(request)
    }

    public func newThreadEnqueueStatus(messageId: String) async throws -> GoatThreadRef? {
        try await ensureCutoverAllowed(operation: "newThreadEnqueueStatus")
        return try await underlying.newThreadEnqueueStatus(messageId: messageId)
    }

    public func pendingNewThreadCreations() async throws -> [NewTaskPendingCreation] {
        try await ensureCutoverAllowed(operation: "pendingNewThreadCreations")
        return try await underlying.pendingNewThreadCreations()
    }

    public var servesPendingNewThreadCreations: Bool {
        cutoverGate.allowsClientStartupSync && underlying.servesPendingNewThreadCreations
    }

    public var canLoadProjectOverview: Bool {
        cutoverGate.allowsClientStartupSync ? underlying.canLoadProjectOverview : false
    }

    public var projectsManagerClient: (any ProjectsManagerClient)? {
        guard cutoverGate.allowsClientStartupSync else { return nil }
        return CutoverGatedProjectsManagerClient(gatedClient: self)
    }

    public func fleetTarget(environmentId: String) -> NewTaskFleetTarget? {
        guard cutoverGate.allowsClientStartupSync else { return nil }
        return (underlying as? any GoatCoreNewTaskFleetClient)?.fleetTarget(environmentId: environmentId)
    }

    public func uploadDraftAttachment(
        transportEnvironmentId: String,
        attachment: ComposerAttachmentItem,
        progress: @escaping @Sendable (Double) -> Void
    ) async throws -> NewTaskUploadedAttachment {
        try await ensureCutoverAllowed(operation: "uploadDraftAttachment")
        guard let fleet = underlying as? any GoatCoreNewTaskFleetClient else {
            throw GoatCoreError.coreBindingNotAttached(operation: "uploadDraftAttachment")
        }
        return try await fleet.uploadDraftAttachment(
            transportEnvironmentId: transportEnvironmentId,
            attachment: attachment,
            progress: progress
        )
    }

    public func startFleetThread(_ request: NewTaskFleetStartRequest) async throws -> GoatThreadRef {
        try await ensureCutoverAllowed(operation: "startFleetThread")
        guard let fleet = underlying as? any GoatCoreNewTaskFleetClient else {
            throw GoatCoreError.coreBindingNotAttached(operation: "startFleetThread")
        }
        return try await fleet.startFleetThread(request)
    }

    public func openFleetMachine(environmentId: String) async throws -> [NewTaskProjectOption] {
        try await ensureCutoverAllowed(operation: "openFleetMachine")
        guard let fleet = underlying as? any GoatCoreNewTaskFleetClient else {
            throw GoatCoreError.coreBindingNotAttached(operation: "openFleetMachine")
        }
        return try await fleet.openFleetMachine(environmentId: environmentId)
    }
}

/// Cutover-gated wrapper for `ProjectsManagerClient` so Add/Manage Project calls never resolve
/// `underlying.projectsManagerClient` or open SQLite before Keychain cutover completes.
private final class CutoverGatedProjectsManagerClient: ProjectsManagerClient, Sendable {
    private let gatedClient: CutoverGatedGoatCoreClient

    init(gatedClient: CutoverGatedGoatCoreClient) {
        self.gatedClient = gatedClient
    }

    private func requireUnderlying(_ operation: String) async throws -> any ProjectsManagerClient {
        try await gatedClient.ensureCutoverAllowed(operation: operation)
        let resolved: (any ProjectsManagerClient)?
        if let deferred = gatedClient.underlying as? DeferredLiveGoatCoreClient {
            resolved = deferred.resolveProjectsManagerClientPostCutover()
        } else {
            resolved = gatedClient.underlying.projectsManagerClient
        }
        guard let inner = resolved else {
            throw GoatCoreError.coreBindingNotAttached(operation: operation)
        }
        return inner
    }

    func loadProjects() async throws -> [ManagedProjectGroup] {
        try await requireUnderlying("loadProjects").loadProjects()
    }

    func loadEnvironments() async throws -> [AddProjectEnvironment] {
        try await requireUnderlying("loadEnvironments").loadEnvironments()
    }

    func setPinned(groupID: String, pinned: Bool) async throws {
        try await requireUnderlying("setPinned").setPinned(groupID: groupID, pinned: pinned)
    }

    func setArchived(groupID: String, archived: Bool) async throws {
        try await requireUnderlying("setArchived").setArchived(groupID: groupID, archived: archived)
    }

    func rename(groupID: String, title: String) async throws {
        try await requireUnderlying("rename").rename(groupID: groupID, title: title)
    }

    func remove(groupID: String) async throws {
        try await requireUnderlying("remove").remove(groupID: groupID)
    }

    func removeMembers(groupID: String, members: [ManagedProjectMember]) async throws {
        try await requireUnderlying("removeMembers").removeMembers(groupID: groupID, members: members)
    }

    func setThreadEnvMode(groupID: String, mode: ProjectThreadEnvMode) async throws {
        try await requireUnderlying("setThreadEnvMode").setThreadEnvMode(groupID: groupID, mode: mode)
    }

    func setSubmoduleMode(groupID: String, mode: ProjectWorktreeSubmoduleMode) async throws {
        try await requireUnderlying("setSubmoduleMode").setSubmoduleMode(groupID: groupID, mode: mode)
    }

    func addLocalProject(environmentID: String, path: String) async throws -> ManagedProjectGroup {
        try await requireUnderlying("addLocalProject").addLocalProject(environmentID: environmentID, path: path)
    }

    func createNewProject(environmentID: String, name: String) async throws -> NewProjectCreation {
        try await requireUnderlying("createNewProject").createNewProject(environmentID: environmentID, name: name)
    }

    func publishRepository(environmentID: String, cwd: String, providerID: String, repository: String) async throws {
        try await requireUnderlying("publishRepository").publishRepository(
            environmentID: environmentID,
            cwd: cwd,
            providerID: providerID,
            repository: repository
        )
    }

    func waitForProject(environmentID: String, projectID: String, timeoutMs: Int) async -> ManagedProjectGroup? {
        guard let inner = try? await requireUnderlying("waitForProject") else { return nil }
        return await inner.waitForProject(environmentID: environmentID, projectID: projectID, timeoutMs: timeoutMs)
    }

    func startProjectClone(
        environmentID: String,
        projectID: String,
        title: String,
        remoteURL: String,
        destinationPath: String
    ) async throws -> String {
        try await requireUnderlying("startProjectClone").startProjectClone(
            environmentID: environmentID,
            projectID: projectID,
            title: title,
            remoteURL: remoteURL,
            destinationPath: destinationPath
        )
    }

    func lookupRepository(environmentID: String, providerID: String, query: String) async throws -> AddProjectRepositoryRef {
        try await requireUnderlying("lookupRepository").lookupRepository(
            environmentID: environmentID,
            providerID: providerID,
            query: query
        )
    }

    func cloneRepository(environmentID: String, remoteURL: String, destinationPath: String) async throws -> ManagedProjectGroup {
        try await requireUnderlying("cloneRepository").cloneRepository(
            environmentID: environmentID,
            remoteURL: remoteURL,
            destinationPath: destinationPath
        )
    }
}
