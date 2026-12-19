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

/// Immutable target descriptor binding a memory delete confirmation to a specific entry and revision.
public struct MemoryDeleteConfirmationTarget: Sendable, Equatable, Identifiable {
    public var id: String { entryId }
    public let entryId: String
    public let title: String
    public let expectedRevision: String
    public let bucket: MemoryBucket
    public let scope: MemoryScope

    public init(
        entryId: String,
        title: String,
        expectedRevision: String,
        bucket: MemoryBucket,
        scope: MemoryScope
    ) {
        self.entryId = entryId
        self.title = title
        self.expectedRevision = expectedRevision
        self.bucket = bucket
        self.scope = scope
    }
}

/// Immutable entry binding an approved queued mutation inside a flush confirmation snapshot.
public struct ApprovedMemoryFlushItem: Sendable, Equatable, Hashable {
    public let mutationId: String
    public let entryId: String
    public let expectedRevision: String
    public let isDelete: Bool

    public init(mutationId: String, entryId: String, expectedRevision: String, isDelete: Bool) {
        self.mutationId = mutationId
        self.entryId = entryId
        self.expectedRevision = expectedRevision
        self.isDelete = isDelete
    }
}

/// Summary descriptor for confirming a pending memory queue flush before mutating host storage.
/// Bound to the exact immutable mutation IDs, revisions, and kinds approved by the operator.
public struct MemoryFlushConfirmationSummary: Sendable, Equatable {
    public let editCount: Int
    public let deleteCount: Int
    public let approvedItems: [ApprovedMemoryFlushItem]

    public init(
        editCount: Int,
        deleteCount: Int,
        approvedItems: [ApprovedMemoryFlushItem] = []
    ) {
        self.editCount = editCount
        self.deleteCount = deleteCount
        self.approvedItems = approvedItems
    }

    public var totalCount: Int {
        editCount + deleteCount
    }

    public var descriptionText: String {
        var parts: [String] = []
        if editCount > 0 {
            parts.append("\(editCount) \(editCount == 1 ? "edit" : "edits")")
        }
        if deleteCount > 0 {
            parts.append("\(deleteCount) \(deleteCount == 1 ? "deletion" : "deletions")")
        }
        let joined = parts.joined(separator: " and ")
        return "Commit \(joined.isEmpty ? "\(totalCount) queued change(s)" : joined) to host memory?"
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
