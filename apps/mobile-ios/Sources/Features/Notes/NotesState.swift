import Foundation

/// Load lifecycle state for the Notes & Artifacts catalog surface.
public enum NotesLoadState: Sendable, Equatable {
    case idle
    case loading
    case loaded
    case offline(String)
    case failed(String)
}

/// Active mode inside the Markdown editor pane.
public enum NoteEditorMode: String, Sendable, Equatable, CaseIterable, Identifiable {
    case write = "Write"
    case preview = "Preview"

    public var id: String { rawValue }
}

/// Filter option across `All`, `Notes`, and `Artifacts`.
public enum NoteKindFilterOption: String, Sendable, Equatable, CaseIterable, Identifiable {
    case all = "All"
    case notes = "Notes"
    case artifacts = "Artifacts"

    public var id: String { rawValue }

    public var itemKind: NoteItemKind? {
        switch self {
        case .all: return nil
        case .notes: return .note
        case .artifacts: return .artifact
        }
    }

    public static func from(_ kind: NoteItemKind?) -> NoteKindFilterOption {
        switch kind {
        case .none: return .all
        case .some(.note): return .notes
        case .some(.artifact): return .artifacts
        }
    }
}

/// Immutable confirmation descriptor binding a destructive delete prompt to a specific note ID and title.
public struct PendingNoteDeleteConfirmation: Sendable, Equatable, Identifiable {
    public var id: String { noteId }
    public let noteId: String
    public let title: String
    public let version: UInt64

    public init(noteId: String, title: String, version: UInt64) {
        self.noteId = noteId
        self.title = title
        self.version = version
    }
}

/// Sheet/pane editing state for either creating a new note or editing an existing note draft.
public struct NotesEditorSheetState: Sendable, Equatable, Identifiable {
    public var id: String {
        isNewNote ? "new-\(kind.rawValue)" : draft.noteId
    }

    public let editorSessionId: UUID
    public let isNewNote: Bool
    public var kind: NoteItemKind
    public var draft: NoteDraft
    public var mode: NoteEditorMode
    public var tagInput: String
    public var isSaving: Bool
    public var validationError: String?

    public init(
        editorSessionId: UUID = UUID(),
        isNewNote: Bool,
        kind: NoteItemKind,
        draft: NoteDraft,
        mode: NoteEditorMode = .write,
        tagInput: String = "",
        isSaving: Bool = false,
        validationError: String? = nil
    ) {
        self.editorSessionId = editorSessionId
        self.isNewNote = isNewNote
        self.kind = kind
        self.draft = draft
        self.mode = mode
        self.tagInput = tagInput
        self.isSaving = isSaving
        self.validationError = validationError
    }
}
