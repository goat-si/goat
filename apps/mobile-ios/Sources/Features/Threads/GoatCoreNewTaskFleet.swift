import Foundation

/// A remote machine reached through a paired host's Pen 2 fleet relay (RN #6520, `use-new-task-fleet.ts`).
public struct NewTaskFleetTarget: Sendable, Equatable, Hashable {
    public let environmentId: String
    public let machineLabel: String
    public let transportEnvironmentId: String

    public init(environmentId: String, machineLabel: String, transportEnvironmentId: String) {
        self.environmentId = environmentId
        self.machineLabel = machineLabel
        self.transportEnvironmentId = transportEnvironmentId
    }
}

/// A draft attachment that has been uploaded to the relaying paired host before `startFleetThread`.
public struct NewTaskUploadedAttachment: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let uploadedAttachmentId: String
    public let transportEnvironmentId: String
    public let fileName: String
    public let mimeType: String

    public init(
        id: String,
        uploadedAttachmentId: String,
        transportEnvironmentId: String,
        fileName: String,
        mimeType: String
    ) {
        self.id = id
        self.uploadedAttachmentId = uploadedAttachmentId
        self.transportEnvironmentId = transportEnvironmentId
        self.fileName = fileName
        self.mimeType = mimeType
    }
}

/// Payload for starting a new thread on a fleet machine via its relaying paired host (`NewTaskDraftScreen.tsx:938-989`).
public struct NewTaskFleetStartRequest: Sendable, Equatable {
    public var threadId: String
    public var commandId: String
    public var messageId: String
    public var createdAt: Date
    public var environmentId: String
    public var transportEnvironmentId: String
    public var machineLabel: String
    public var projectId: String
    public var cwd: String?
    public var workspace: NewTaskWorkspaceSelection
    public var configuration: ComposerConfiguration
    public var text: String
    public var uploadedAttachments: [NewTaskUploadedAttachment]

    public init(
        threadId: String,
        commandId: String,
        messageId: String,
        createdAt: Date,
        environmentId: String,
        transportEnvironmentId: String,
        machineLabel: String,
        projectId: String,
        cwd: String?,
        workspace: NewTaskWorkspaceSelection,
        configuration: ComposerConfiguration,
        text: String,
        uploadedAttachments: [NewTaskUploadedAttachment]
    ) {
        self.threadId = threadId
        self.commandId = commandId
        self.messageId = messageId
        self.createdAt = createdAt
        self.environmentId = environmentId
        self.transportEnvironmentId = transportEnvironmentId
        self.machineLabel = machineLabel
        self.projectId = projectId
        self.cwd = cwd
        self.workspace = workspace
        self.configuration = configuration
        self.text = text
        self.uploadedAttachments = uploadedAttachments
    }
}

/// Fleet start failure classification (RN #6520, `NewTaskDraftScreen.tsx:973-976`):
/// `.refused` rotates `commandId` so editing and retrying avoids `idempotency_conflict`;
/// `.unknownOutcome` preserves `commandId` so retrying deduplicates safely.
public enum NewTaskFleetStartError: Error, Sendable, Equatable, LocalizedError {
    case refused(String)
    case unknownOutcome(String)

    public var errorDescription: String? {
        switch self {
        case .refused(let message), .unknownOutcome(let message):
            return message
        }
    }
}

/// Optional fleet capability discovered on `GoatCoreClientProtocol` via `client as? any GoatCoreNewTaskFleetClient`.
public protocol GoatCoreNewTaskFleetClient: Sendable {
    func fleetTarget(environmentId: String) -> NewTaskFleetTarget?
    func uploadDraftAttachment(
        transportEnvironmentId: String,
        attachment: ComposerAttachmentItem,
        progress: @escaping @Sendable (Double) -> Void
    ) async throws -> NewTaskUploadedAttachment
    /// Deletes an unused pending draft upload on the paired host (`delete_attachment_upload`, PR #6872 `#6592`).
    func deleteAttachmentUpload(
        transportEnvironmentId: String,
        attachmentId: String
    ) async throws
    func startFleetThread(_ request: NewTaskFleetStartRequest) async throws -> GoatThreadRef
    /// RN `fleet.open` (`get_machine_new_thread_options`, `new-task-flow-provider.tsx:539-566`): the fleet machine's
    /// projects, loaded when New thread picks it.
    func openFleetMachine(environmentId: String) async throws -> [NewTaskProjectOption]
}

extension GoatCoreNewTaskFleetClient {
    public func deleteAttachmentUpload(
        transportEnvironmentId: String,
        attachmentId: String
    ) async throws {}

    public func openFleetMachine(environmentId: String) async throws -> [NewTaskProjectOption] {
        throw GoatCoreError.coreBindingNotAttached(operation: "openFleetMachine")
    }
}
