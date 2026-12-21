import Foundation

/// New-thread operations (S8c), inherited by `GoatCoreClientProtocol` so the shared protocol file stays small.
public protocol GoatCoreNewTaskClient: Sendable {
    /// Projects, machines and models a new thread can use (RN environment projects + connections).
    func loadNewTaskContext() async throws -> NewTaskContextSnapshot
    /// RN `projectEnvironment.openScratch` `{ environmentId, input: {} }`.
    func openScratchLocation(environmentId: String) async throws -> NewTaskStartLocation
    /// RN `vcsEnvironment.readRefs` `{ environmentId, input: { cwd, query, refKind, cursor | refresh } }`.
    func loadNewTaskBranches(
        environmentId: String,
        cwd: String,
        query: String,
        refKind: NewTaskRefKind,
        cursor: Int?,
        refresh: Bool
    ) async throws -> NewTaskBranchPage
    /// RN `vcsEnvironment.switchRef` `{ environmentId, input: { cwd, refName } }`; returns the ref name Git reports.
    func switchNewTaskBranch(environmentId: String, cwd: String, refName: String) async throws -> String?
    /// RN `enqueueThreadOutboxMessage` for a new thread (`NewTaskDraftScreen.tsx:901-917`). Returns only after the
    /// pending first message is committed to the device's local outbox, which survives a restart and delivers later
    /// (offline included). On return the outbox owns the attachment files: it has copied them into its own storage,
    /// so the draft may delete its copies. Idempotent by `messageId`: a repeat returns the same thread and adds nothing.
    func enqueueNewThread(_ request: NewTaskEnqueueRequest) async throws -> GoatThreadRef
    /// The thread a previously enqueued `messageId` created, or nil when the outbox never committed it (startup
    /// reconciliation after a crash between enqueue and draft cleanup).
    func newThreadEnqueueStatus(messageId: String) async throws -> GoatThreadRef?
    /// Pending new-thread creations currently held in the durable outbox, independent of draft records.
    func pendingNewThreadCreations() async throws -> [NewTaskPendingCreation]
    /// Whether this client lists pending creations at all. False (the default) keeps Unsent as it was before the
    /// listing existed; a client that serves the call and then fails shows the failure with a retry.
    var servesPendingNewThreadCreations: Bool { get }
    /// The 12C Add project client, when this core can manage projects; nil hides Add new project.
    var projectsManagerClient: (any ProjectsManagerClient)? { get }
    /// Whether all project overview operations and data are available without resolving a live client.
    var canLoadProjectOverview: Bool { get }
}

/// New-thread operations (S8c). They are protocol requirements, so a client that implements them is called through
/// the protocol; every client that does not (the unconfigured and cutover clients, test doubles) throws
/// `coreBindingNotAttached` from these defaults and the screens show the error instead of fake data.
extension GoatCoreNewTaskClient {
    public func loadNewTaskContext() async throws -> NewTaskContextSnapshot {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadNewTaskContext")
    }

    public func openScratchLocation(environmentId: String) async throws -> NewTaskStartLocation {
        throw GoatCoreError.coreBindingNotAttached(operation: "openScratchLocation(\(environmentId))")
    }

    public func loadNewTaskBranches(
        environmentId: String,
        cwd: String,
        query: String,
        refKind: NewTaskRefKind,
        cursor: Int?,
        refresh: Bool
    ) async throws -> NewTaskBranchPage {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadNewTaskBranches(\(environmentId))")
    }

    public func switchNewTaskBranch(environmentId: String, cwd: String, refName: String) async throws -> String? {
        throw GoatCoreError.coreBindingNotAttached(operation: "switchNewTaskBranch(\(environmentId))")
    }

    public func enqueueNewThread(_ request: NewTaskEnqueueRequest) async throws -> GoatThreadRef {
        throw GoatCoreError.coreBindingNotAttached(operation: "enqueueNewThread(\(request.environmentId))")
    }

    public func newThreadEnqueueStatus(messageId: String) async throws -> GoatThreadRef? {
        throw GoatCoreError.coreBindingNotAttached(operation: "newThreadEnqueueStatus")
    }

    public func pendingNewThreadCreations() async throws -> [NewTaskPendingCreation] {
        throw GoatCoreError.coreBindingNotAttached(operation: "pendingNewThreadCreations")
    }

    public var servesPendingNewThreadCreations: Bool { false }

    public var projectsManagerClient: (any ProjectsManagerClient)? { nil }
    public var canLoadProjectOverview: Bool { false }
}
