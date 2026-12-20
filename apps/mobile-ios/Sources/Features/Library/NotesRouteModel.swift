import Foundation
import Observation

public enum NotesPathValidationError: Error, Sendable, Equatable {
    case invalidPath
    case duplicatePath

    public var message: String {
        switch self {
        case .invalidPath:
            return NotesPathValidator.invalidPathMessage
        case .duplicatePath:
            return NotesPathValidator.duplicatePathMessage
        }
    }
}

/// Pure validation and list state for the native `Notes` screen (RN `NotesRouteScreen.tsx`,
/// matching `packages/contracts/src/notes.ts` `NotePath` schema verbatim).
public enum NotesPathValidator {
    public static let maxPathLength = 300
    public static let maxFolderLength = 120
    public static let invalidPathMessage =
        "Use note.md or folder/note.md without hidden or empty path segments."
    public static let duplicatePathMessage =
        "A note with this path already exists. Open it from the list."

    private static func isValidSegment(_ segment: String) -> Bool {
        guard !segment.isEmpty,
              !segment.hasPrefix("."),
              segment.trimmingCharacters(in: .whitespacesAndNewlines) == segment
        else {
            return false
        }
        for scalar in segment.unicodeScalars {
            let v = scalar.value
            if v <= 0x1F || v == 0x7F || scalar == "\\" || scalar == "/" || scalar == ":" {
                return false
            }
        }
        return true
    }

    /// Validates a single top-level notes subfolder name (matching `NotePath`'s 1-folder rule).
    public static func isValidFolder(_ folder: String) -> Bool {
        let canonical = folder.precomposedStringWithCanonicalMapping
        return canonical.utf16.count <= maxFolderLength && isValidSegment(canonical)
    }

    /// Validates a canonical note path matching `packages/contracts/src/notes.ts` `NotePath`:
    /// NFC normalized, <= 300 UTF-16 units, ends with lowercase `.md`, at most one folder (<= 120 UTF-16 units),
    /// non-empty filename stem, no hidden/whitespace-padded/control-char/colon/backslash segments.
    public static func validate(_ raw: String, existingPaths: Set<String> = []) -> Result<String, NotesPathValidationError> {
        let canonical = raw.trimmingCharacters(in: .whitespacesAndNewlines).precomposedStringWithCanonicalMapping
        guard !canonical.isEmpty,
              canonical.utf16.count <= maxPathLength,
              canonical.hasSuffix(".md")
        else {
            return .failure(.invalidPath)
        }
        let segments = canonical.split(separator: "/", omittingEmptySubsequences: false).map(String.init)
        guard segments.count == 1 || segments.count == 2 else {
            return .failure(.invalidPath)
        }
        if segments.count == 2, segments[0].utf16.count > maxFolderLength {
            return .failure(.invalidPath)
        }
        guard segments.allSatisfy(isValidSegment),
              let file = segments.last,
              file.count > ".md".count
        else {
            return .failure(.invalidPath)
        }
        if existingPaths.contains(canonical) {
            return .failure(.duplicatePath)
        }
        return .success(canonical)
    }
}

public struct NotesHubOption: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let label: String
    public let isConnected: Bool
    public let canEdit: Bool

    public init(id: String, label: String, isConnected: Bool = true, canEdit: Bool = true) {
        self.id = id
        self.label = label
        self.isConnected = isConnected
        self.canEdit = canEdit
    }
}

public struct NotesListRow: Identifiable, Sendable, Equatable, Hashable {
    public enum SyncState: Sendable, Equatable, Hashable {
        case synced
        case pending
        case conflict

        public var label: String? {
            switch self {
            case .synced: return nil
            case .pending: return "Draft in this session"
            case .conflict: return "Conflict needs review"
            }
        }
    }

    public var id: String { path }
    public let path: String
    public let title: String
    public let preview: String?
    public let folder: String?
    public let status: String
    public let pinned: Bool
    public let sync: SyncState

    public var groupLabel: String {
        if pinned { return "Pinned" }
        return folder ?? "Notes"
    }

    public init(
        path: String,
        title: String,
        preview: String? = nil,
        folder: String? = nil,
        status: String = "Active",
        pinned: Bool = false,
        sync: SyncState = .synced
    ) {
        self.path = path
        self.title = title
        self.preview = preview
        self.folder = folder
        self.status = status
        self.pinned = pinned
        self.sync = sync
    }
}

/// Pure view model for `NotesRouteView` (RN `NotesRouteScreen.tsx`).
@Observable
@MainActor
public final class NotesRouteViewModel {
    public var hubs: [NotesHubOption]
    public var selectedHubID: String?
    public var newNotePath: String = ""
    public var inlineError: String?
    public var hostError: String?
    public var isLoading: Bool = false
    public var isTruncated: Bool = false
    private var rowsByHub: [String: [NotesListRow]] = [:]
    public var rows: [NotesListRow] {
        get { selectedHub.flatMap { rowsByHub[$0.id] } ?? [] }
        set { if let hub = selectedHub { rowsByHub[hub.id] = newValue } }
    }

    public init(
        hubs: [NotesHubOption] = [],
        selectedHubID: String? = nil,
        hostError: String? = nil,
        rows: [NotesListRow] = []
    ) {
        self.hubs = hubs
        self.selectedHubID = selectedHubID ?? hubs.first?.id
        self.hostError = hostError
        self.rows = rows
    }

    public var selectedHub: NotesHubOption? {
        hubs.first(where: { $0.id == selectedHubID })
    }

    public var canCreateNote: Bool {
        selectedHub?.canEdit == true && !newNotePath.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    public func selectHub(_ id: String) {
        guard id != selectedHubID, hubs.contains(where: { $0.id == id }) else { return }
        newNotePath = ""
        selectedHubID = id
        inlineError = nil
    }

    @discardableResult
    public func createNote() -> NotesListRow? {
        guard selectedHub?.canEdit == true else {
            inlineError = "This connection has read-only access."
            return nil
        }
        let existing = Set(rows.map(\.path))
        switch NotesPathValidator.validate(newNotePath, existingPaths: existing) {
        case .failure(let error):
            inlineError = error.message
            return nil
        case .success(let canonical):
            inlineError = nil
            let parts = canonical.split(separator: "/").map(String.init)
            let fileName = parts.last ?? canonical
            let title = fileName.hasSuffix(".md") ? String(fileName.dropLast(3)) : fileName
            let folder = parts.count > 1 ? parts.dropLast().joined(separator: "/") : nil
            let row = NotesListRow(
                path: canonical,
                title: title,
                preview: nil,
                folder: folder,
                status: "Draft",
                pinned: false,
                sync: .pending
            )
            rows.append(row)
            newNotePath = ""
            return row
        }
    }
}
