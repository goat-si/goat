import Foundation

/// Load lifecycle state for the Memory v2 browser surface.
public enum MemoryLoadState: Sendable, Equatable {
    case idle
    case loading
    case loaded
    case offline(String)
    case failed(String)
}

/// Top-level bucket tab separating `Shared` memory from `Bot` memory.
public enum MemoryBucketTab: String, Sendable, Equatable, CaseIterable, Identifiable {
    case shared = "Shared"
    case bot = "Bot"

    public var id: String { rawValue }
}

/// Floating Undo Toast descriptor tied to the most recently queued memory mutation.
public struct MemoryUndoToastState: Sendable, Equatable, Identifiable {
    public var id: String { mutationId }
    public let mutationId: String
    public let entryId: String
    public let message: String
    public let isDelete: Bool

    public init(
        mutationId: String,
        entryId: String,
        message: String,
        isDelete: Bool
    ) {
        self.mutationId = mutationId
        self.entryId = entryId
        self.message = message
        self.isDelete = isDelete
    }
}

/// Sheet editing state for queueing a revision-guarded memory edit.
public struct MemoryEditDraftState: Sendable, Equatable, Identifiable {
    public var id: String { entryId }
    public let entryId: String
    public let expectedRevision: String
    public let bucket: MemoryBucket
    public let scope: MemoryScope
    public var title: String
    public var content: String
    public var tagsText: String
    public var validationError: String?
    public var isSubmitting: Bool

    public init(
        entryId: String,
        expectedRevision: String,
        bucket: MemoryBucket,
        scope: MemoryScope,
        title: String,
        content: String,
        tagsText: String,
        validationError: String? = nil,
        isSubmitting: Bool = false
    ) {
        self.entryId = entryId
        self.expectedRevision = expectedRevision
        self.bucket = bucket
        self.scope = scope
        self.title = title
        self.content = content
        self.tagsText = tagsText
        self.validationError = validationError
        self.isSubmitting = isSubmitting
    }
}
