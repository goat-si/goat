import Foundation
import Observation

public enum NotesPathValidationError: Error, Sendable, Equatable {
    case invalidPath
    case duplicatePath

    public var message: String {
        localizedMessage()
    }

    public func localizedMessage(locale: Locale = GoatL10n.activeLocale) -> String {
        switch self {
        case .invalidPath:
            return NotesL10n.invalidPathMessage(locale: locale)
        case .duplicatePath:
            return NotesL10n.duplicatePathMessage(locale: locale)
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
    public let accessState: NotesHubAccessState

    public init(
        id: String,
        label: String,
        isConnected: Bool = true,
        canEdit: Bool = true,
        accessState: NotesHubAccessState? = nil
    ) {
        self.id = id
        self.label = label
        self.isConnected = isConnected
        self.canEdit = canEdit
        self.accessState = accessState ?? (canEdit ? .editable : (isConnected ? .connectionReadOnly : .offline))
    }
}

public struct NotesListRow: Identifiable, Sendable, Equatable, Hashable {
    public enum SyncState: Sendable, Equatable, Hashable {
        case synced
        case pending
        case conflict

        public var label: String? {
            localizedLabel()
        }

        public func localizedLabel(locale: Locale = GoatL10n.activeLocale) -> String? {
            switch self {
            case .synced: return nil
            case .pending: return NotesL10n.syncPending(locale: locale)
            case .conflict: return NotesL10n.syncConflict(locale: locale)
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
        localizedGroupLabel()
    }

    public func localizedGroupLabel(locale: Locale = GoatL10n.activeLocale) -> String {
        if pinned { return NotesL10n.groupPinned(locale: locale) }
        return folder ?? NotesL10n.title(locale: locale)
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
    /// The last answer of each hub. A hub that has none may have notes nobody has seen.
    private var answeredByHub: [String: [NotesListRow]] = [:]
    private var loadGeneration: UInt64 = 0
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

    enum ListState: Equatable { case notes, loading, unknown, none }

    /// "No notes" is only said once the hub has answered.
    var listState: ListState {
        if !rows.isEmpty { return .notes }
        guard let hub = selectedHub else { return .none }
        if answeredByHub[hub.id] != nil { return .none }
        return !hub.isConnected || hostError != nil ? .unknown : .loading
    }

    public var canCreateNote: Bool {
        selectedHub?.canEdit == true && !newNotePath.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    /// Returns an access notice ONLY when a hub is genuinely read-only or host-view-only.
    /// Never shows `"This connection has read-only access."` while probing (`.checking`),
    /// offline (`.offline`), or when paired with valid `orchestration:operate` on a legacy host (`.hostUnsupported`).
    public func accessBanner(for hub: NotesHubOption, locale: Locale = GoatL10n.activeLocale) -> String? {
        switch hub.accessState {
        case .editable, .checking, .offline:
            return nil
        case .hostUnsupported:
            return NotesL10n.hostReadOnlyNotice(locale: locale)
        case .connectionReadOnly:
            return NotesL10n.readOnlyConnectionNotice(locale: locale)
        }
    }

    public func selectHub(_ id: String) {
        guard id != selectedHubID, hubs.contains(where: { $0.id == id }) else { return }
        newNotePath = ""
        selectedHubID = id
        inlineError = nil
    }

    /// Loads live notes for the currently selected hub and merges outbox drafts/conflicts,
    /// fenced by `loadGeneration` so rapid hub switches or returns never apply stale feeds.
    public func loadSelectedHubNotes(
        client: any GoatCoreClientProtocol,
        outbox: GoatNotesOutboxStore? = nil
    ) async {
        guard let hub = selectedHub else { return }
        loadGeneration &+= 1
        let generation = loadGeneration
        guard hub.isConnected else {
            isLoading = false
            hostError = nil
            mergeOutboxRows(for: hub.id, base: answeredByHub[hub.id] ?? [], client: client, outbox: outbox)
            return
        }
        isLoading = true
        hostError = nil
        defer {
            if generation == loadGeneration {
                isLoading = false
            }
        }
        do {
            let feed = try await client.loadNotesFeed(environmentID: hub.id)
            guard generation == loadGeneration, selectedHubID == hub.id else { return }
            isTruncated = feed.truncated
            if let hubIndex = hubs.firstIndex(where: { $0.id == hub.id }) {
                let existing = hubs[hubIndex]
                if existing.canEdit != feed.canEdit || existing.accessState != feed.accessState {
                    hubs[hubIndex] = NotesHubOption(
                        id: existing.id,
                        label: existing.label,
                        isConnected: existing.isConnected,
                        canEdit: feed.canEdit,
                        accessState: feed.accessState
                    )
                }
            }
            answeredByHub[hub.id] = feed.notes
            mergeOutboxRows(for: hub.id, base: feed.notes, client: client, outbox: outbox)
        } catch {
            guard generation == loadGeneration, selectedHubID == hub.id else { return }
            isTruncated = false
            hostError = error.localizedDescription
            mergeOutboxRows(for: hub.id, base: answeredByHub[hub.id] ?? [], client: client, outbox: outbox)
        }
    }

    /// Called when returning from `NoteDetailView`: refreshes the selected hub from the host so
    /// newly created notes appear and deleted notes disappear instead of merging stale `.synced` rows (`S1-P0-6`).
    public func refreshOnReturn(
        client: any GoatCoreClientProtocol,
        outbox: GoatNotesOutboxStore? = nil
    ) async {
        await loadSelectedHubNotes(client: client, outbox: outbox)
    }

    public func mergeOutboxRows(
        for hubID: String,
        base: [NotesListRow],
        client: any GoatCoreClientProtocol,
        outbox: GoatNotesOutboxStore? = nil
    ) {
        var byPath: [String: NotesListRow] = Dictionary(uniqueKeysWithValues: base.map { ($0.path, $0) })
        let store = outbox ?? GoatNotesOutboxStore.forClient(client)
        for draft in store.entries(environmentID: hubID) {
            let sync: NotesListRow.SyncState = draft.isConflict ? .conflict : .pending
            let existing = byPath[draft.path]
            let parts = draft.path.split(separator: "/").map(String.init)
            let fileName = parts.last ?? draft.path
            let draftTitle = draft.title.flatMap { $0.isEmpty ? nil : $0 }
            let title = draftTitle ?? existing?.title ?? (fileName.hasSuffix(".md") ? String(fileName.dropLast(3)) : fileName)
            let folder = parts.count > 1 ? parts.dropLast().joined(separator: "/") : nil
            let preview = draft.body
                .split(whereSeparator: \.isNewline)
                .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
                .first(where: { !$0.isEmpty })
                .map { String($0.prefix(120)) } ?? existing?.preview
            byPath[draft.path] = NotesListRow(
                path: draft.path,
                title: title,
                preview: preview,
                folder: folder,
                status: draft.status.label,
                pinned: existing?.pinned ?? false,
                sync: sync
            )
        }
        rowsByHub[hubID] = byPath.values.sorted { lhs, rhs in
            if lhs.pinned != rhs.pinned { return lhs.pinned }
            if lhs.groupLabel != rhs.groupLabel { return lhs.groupLabel < rhs.groupLabel }
            return lhs.path < rhs.path
        }
    }

    @discardableResult
    public func createNote(locale: Locale = GoatL10n.activeLocale) -> NotesListRow? {
        guard let hub = selectedHub, hub.canEdit else {
            if let hub = selectedHub, hub.accessState == .hostUnsupported {
                inlineError = NotesL10n.hostReadOnlyNotice(locale: locale)
            } else {
                inlineError = NotesL10n.readOnlyConnectionNotice(locale: locale)
            }
            return nil
        }
        let existing = Set(rows.map(\.path))
        switch NotesPathValidator.validate(newNotePath, existingPaths: existing) {
        case .failure(let error):
            inlineError = error.localizedMessage(locale: locale)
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
                status: NotesL10n.statusDraft(locale: locale),
                pinned: false,
                sync: .pending
            )
            rows.append(row)
            newNotePath = ""
            return row
        }
    }
}
