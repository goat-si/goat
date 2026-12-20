import Foundation

/// Recorded attachment upload call on `PreviewGoatCoreClient` (test spy).
public struct PreviewFleetUploadRequest: Sendable, Equatable {
    public let transportEnvironmentId: String
    public let attachment: ComposerAttachmentItem

    public init(transportEnvironmentId: String, attachment: ComposerAttachmentItem) {
        self.transportEnvironmentId = transportEnvironmentId
        self.attachment = attachment
    }
}

private final class PreviewNewTaskFleetBacking: @unchecked Sendable {
    let lock = NSLock()
    var targetsByEnvironmentID: [String: NewTaskFleetTarget] = [
        "cc-linux-01": NewTaskFleetTarget(
            environmentId: "cc-linux-01",
            machineLabel: "cc-linux-01",
            transportEnvironmentId: "mac-studio"
        ),
    ]
    var uploadSequence = 0
    var recordedUploads: [PreviewFleetUploadRequest] = []
    var uploadedAttachments: [NewTaskUploadedAttachment] = []
    var recordedStarts: [NewTaskFleetStartRequest] = []
    var uploadHandler: (@Sendable (String, ComposerAttachmentItem, @escaping @Sendable (Double) -> Void) async throws -> NewTaskUploadedAttachment)?
    var startHandler: (@Sendable (NewTaskFleetStartRequest) async throws -> GoatThreadRef)?
    var openHandler: (@Sendable (String) async throws -> [NewTaskProjectOption])?
}

private final class PreviewNewTaskFleetRegistry: @unchecked Sendable {
    static let shared = PreviewNewTaskFleetRegistry()
    private let lock = NSLock()
    private let table = NSMapTable<AnyObject, PreviewNewTaskFleetBacking>.weakToStrongObjects()

    func backing(for client: PreviewGoatCoreClient) -> PreviewNewTaskFleetBacking {
        lock.withLock {
            if let existing = table.object(forKey: client) {
                return existing
            }
            let created = PreviewNewTaskFleetBacking()
            table.setObject(created, forKey: client)
            return created
        }
    }
}

extension PreviewGoatCoreClient: GoatCoreNewTaskFleetClient {
    private var fleetBacking: PreviewNewTaskFleetBacking {
        PreviewNewTaskFleetRegistry.shared.backing(for: self)
    }

    public func fleetTarget(environmentId: String) -> NewTaskFleetTarget? {
        let backing = fleetBacking
        return backing.lock.withLock { backing.targetsByEnvironmentID[environmentId] }
    }

    public func uploadDraftAttachment(
        transportEnvironmentId: String,
        attachment: ComposerAttachmentItem,
        progress: @escaping @Sendable (Double) -> Void
    ) async throws -> NewTaskUploadedAttachment {
        let backing = fleetBacking
        let handler = backing.lock.withLock { () -> (@Sendable (String, ComposerAttachmentItem, @escaping @Sendable (Double) -> Void) async throws -> NewTaskUploadedAttachment)? in
            backing.recordedUploads.append(
                PreviewFleetUploadRequest(transportEnvironmentId: transportEnvironmentId, attachment: attachment)
            )
            return backing.uploadHandler
        }
        if let handler {
            let uploaded = try await handler(transportEnvironmentId, attachment, progress)
            backing.lock.withLock { backing.uploadedAttachments.append(uploaded) }
            return uploaded
        }
        if let forcedError { throw forcedError }
        progress(1.0)
        return backing.lock.withLock {
            backing.uploadSequence += 1
            let uploaded = NewTaskUploadedAttachment(
                id: attachment.id,
                uploadedAttachmentId: "att-fleet-\(backing.uploadSequence)",
                transportEnvironmentId: transportEnvironmentId,
                fileName: attachment.fileName,
                mimeType: attachment.mimeType
            )
            backing.uploadedAttachments.append(uploaded)
            return uploaded
        }
    }

    public func startFleetThread(_ request: NewTaskFleetStartRequest) async throws -> GoatThreadRef {
        let backing = fleetBacking
        let handler = backing.lock.withLock { () -> (@Sendable (NewTaskFleetStartRequest) async throws -> GoatThreadRef)? in
            backing.recordedStarts.append(request)
            return backing.startHandler
        }
        if let handler {
            return try await handler(request)
        }
        if let forcedError { throw forcedError }
        return GoatThreadRef(
            environmentId: request.transportEnvironmentId,
            threadId: "goat2-remote:\(request.environmentId):\(request.threadId)"
        )
    }

    // MARK: - Test spies & controls

    /// Opening a fleet machine returns its projects from the new-task snapshot, unless a test sets `fleetOpenHandler`.
    public func openFleetMachine(environmentId: String) async throws -> [NewTaskProjectOption] {
        let backing = fleetBacking
        if let handler = backing.lock.withLock({ backing.openHandler }) {
            return try await handler(environmentId)
        }
        return newTaskContext.projects.filter { $0.environmentId == environmentId }
    }

    /// Test hook: what opening a fleet machine returns (its projects), or throws.
    public var fleetOpenHandler: (@Sendable (String) async throws -> [NewTaskProjectOption])? {
        get {
            let backing = fleetBacking
            return backing.lock.withLock { backing.openHandler }
        }
        set {
            let backing = fleetBacking
            backing.lock.withLock { backing.openHandler = newValue }
        }
    }

    public var fleetTargetsByEnvironmentID: [String: NewTaskFleetTarget] {
        get {
            let backing = fleetBacking
            return backing.lock.withLock { backing.targetsByEnvironmentID }
        }
        set {
            let backing = fleetBacking
            backing.lock.withLock { backing.targetsByEnvironmentID = newValue }
        }
    }

    public var fleetUploadHandler: (@Sendable (String, ComposerAttachmentItem, @escaping @Sendable (Double) -> Void) async throws -> NewTaskUploadedAttachment)? {
        get {
            let backing = fleetBacking
            return backing.lock.withLock { backing.uploadHandler }
        }
        set {
            let backing = fleetBacking
            backing.lock.withLock { backing.uploadHandler = newValue }
        }
    }

    public var fleetStartHandler: (@Sendable (NewTaskFleetStartRequest) async throws -> GoatThreadRef)? {
        get {
            let backing = fleetBacking
            return backing.lock.withLock { backing.startHandler }
        }
        set {
            let backing = fleetBacking
            backing.lock.withLock { backing.startHandler = newValue }
        }
    }

    public var recordedFleetUploadRequests: [PreviewFleetUploadRequest] {
        let backing = fleetBacking
        return backing.lock.withLock { backing.recordedUploads }
    }

    public var uploadedFleetAttachments: [NewTaskUploadedAttachment] {
        let backing = fleetBacking
        return backing.lock.withLock { backing.uploadedAttachments }
    }

    public var recordedFleetStartRequests: [NewTaskFleetStartRequest] {
        let backing = fleetBacking
        return backing.lock.withLock { backing.recordedStarts }
    }
}
