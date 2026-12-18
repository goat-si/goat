import Foundation
import Observation

/// Presentation ViewModel for the Notes & Artifacts surface: deterministic search/tag/kind/pinned
/// filtering, markdown draft editing with preview toggle, `expected_version` conflict resolution,
/// and loading/empty/error/offline states.
@Observable
@MainActor
public final class NotesViewModel {
    private let client: any NotesClientProtocol
    private let nowProvider: @Sendable () -> UInt64

    public private(set) var loadState: NotesLoadState = .idle
    public private(set) var records: [NoteRecord] = []
    public var filter: NoteFilter = NoteFilter()
    public var editorState: NotesEditorSheetState?
    public private(set) var activeConflict: NoteConflict?
    public private(set) var lastConflictOutcome: NoteConflictOutcome?
    public private(set) var bannerMessage: String?
    public private(set) var isResolvingConflict: Bool = false

    public init(
        client: any NotesClientProtocol,
        nowProvider: @escaping @Sendable () -> UInt64 = {
            UInt64(Date().timeIntervalSince1970 * 1000)
        }
    ) {
        self.client = client
        self.nowProvider = nowProvider
    }

    // MARK: - Derived Catalog Queries

    /// Deterministic ordering matching Rust `NotesStore::filtered_notes`:
    /// pinned first, then `updatedAtMs` descending, then `noteId` ascending.
    public var filteredNotes: [NoteRecord] {
        let query = filter.query.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let requiredTags = NotesValidation.normalizeTagsLossy(filter.requiredTags)

        let matched = records.filter { note in
            if filter.pinnedOnly && !note.pinned {
                return false
            }
            if let kind = filter.kind, note.kind != kind {
                return false
            }
            if !requiredTags.allSatisfy({ required in note.tags.contains(required) }) {
                return false
            }
            if query.isEmpty {
                return true
            }
            return note.title.lowercased().contains(query)
                || note.body.lowercased().contains(query)
                || note.tags.contains(where: { $0.lowercased().contains(query) })
        }

        return matched.sorted { lhs, rhs in
            if lhs.pinned != rhs.pinned {
                return lhs.pinned && !rhs.pinned
            }
            if lhs.updatedAtMs != rhs.updatedAtMs {
                return lhs.updatedAtMs > rhs.updatedAtMs
            }
            return lhs.noteId < rhs.noteId
        }
    }

    /// All unique normalized tags across the catalog sorted ascending.
    public var allTags: [String] {
        var set = Set<String>()
        for note in records {
            for tag in note.tags {
                set.insert(tag)
            }
        }
        return set.sorted()
    }

    public var hasActiveFilters: Bool {
        !filter.query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            || !filter.requiredTags.isEmpty
            || filter.kind != nil
            || filter.pinnedOnly
    }

    public var selectedKindOption: NoteKindFilterOption {
        get { NoteKindFilterOption.from(filter.kind) }
        set { filter.kind = newValue.itemKind }
    }

    // MARK: - Loading & Filtering

    public func load() async {
        loadState = .loading
        bannerMessage = nil
        do {
            let loaded = try await client.loadCatalog()
            records = loaded
            loadState = .loaded
        } catch let error as NotesDomainError {
            if case .offline = error {
                loadState = .offline(error.localizedDescription)
            } else {
                loadState = .failed(error.localizedDescription)
            }
        } catch {
            loadState = .failed(error.localizedDescription)
        }
    }

    public func setQuery(_ query: String) {
        filter.query = query
    }

    public func toggleTagFilter(_ tag: String) {
        let normalized = tag.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !normalized.isEmpty else { return }
        if let index = filter.requiredTags.firstIndex(of: normalized) {
            filter.requiredTags.remove(at: index)
        } else {
            filter.requiredTags.append(normalized)
            filter.requiredTags.sort()
        }
    }

    public func setKindFilter(_ kind: NoteItemKind?) {
        filter.kind = kind
    }

    public func setPinnedOnly(_ pinnedOnly: Bool) {
        filter.pinnedOnly = pinnedOnly
    }

    public func clearFilters() {
        filter = NoteFilter()
    }

    public func dismissBanner() {
        bannerMessage = nil
    }

    // MARK: - Draft Editing

    public func openNewNote(kind: NoteItemKind = .note) {
        activeConflict = nil
        let draft = NoteDraft(
            noteId: "",
            baseVersion: 0,
            title: "",
            body: "",
            tags: [],
            updatedAtMs: nowProvider(),
            dirty: false
        )
        editorState = NotesEditorSheetState(
            isNewNote: true,
            kind: kind,
            draft: draft,
            mode: .write
        )
    }

    public func openNote(_ record: NoteRecord) {
        if activeConflict?.noteId != record.noteId {
            activeConflict = nil
        }
        let draft = NoteDraft(
            noteId: record.noteId,
            baseVersion: record.version,
            title: record.title,
            body: record.body,
            tags: record.tags,
            updatedAtMs: record.updatedAtMs,
            dirty: false
        )
        editorState = NotesEditorSheetState(
            isNewNote: false,
            kind: record.kind,
            draft: draft,
            mode: .write
        )
    }

    public func closeEditor() {
        editorState = nil
        activeConflict = nil
    }

    public func setEditorMode(_ mode: NoteEditorMode) {
        editorState?.mode = mode
    }

    public func setEditorKind(_ kind: NoteItemKind) {
        guard editorState?.isNewNote == true else { return }
        editorState?.kind = kind
    }

    public func updateDraft(
        title: String? = nil,
        body: String? = nil,
        tags: [String]? = nil
    ) {
        guard var current = editorState else { return }
        if let title { current.draft.title = title }
        if let body { current.draft.body = body }
        if let tags { current.draft.tags = tags }
        current.draft.updatedAtMs = nowProvider()
        current.validationError = nil

        if current.isNewNote {
            current.draft.dirty = !current.draft.title.isEmpty
                || !current.draft.body.isEmpty
                || !current.draft.tags.isEmpty
        } else if let committed = records.first(where: { $0.noteId == current.draft.noteId }) {
            current.draft.dirty = current.draft.title != committed.title
                || current.draft.body != committed.body
                || current.draft.tags != committed.tags
        } else {
            current.draft.dirty = true
        }
        editorState = current

        if var conflict = activeConflict, conflict.noteId == current.draft.noteId {
            conflict.localTitle = current.draft.title
            conflict.localBody = current.draft.body
            conflict.localTags = current.draft.tags
            activeConflict = conflict
        }
    }

    @discardableResult
    public func addDraftTag(_ rawTag: String) -> Bool {
        guard var current = editorState else { return false }
        do {
            let normalized = try NotesValidation.validateAndNormalizeTags(current.draft.tags + [rawTag])
            current.tagInput = ""
            current.validationError = nil
            editorState = current
            updateDraft(tags: normalized)
            return true
        } catch let error as NotesDomainError {
            current.validationError = error.localizedDescription
            editorState = current
            return false
        } catch {
            current.validationError = error.localizedDescription
            editorState = current
            return false
        }
    }

    public func removeDraftTag(_ tag: String) {
        guard let current = editorState else { return }
        let remaining = current.draft.tags.filter { $0 != tag }
        updateDraft(tags: remaining)
    }

    // MARK: - Save & Optimistic Concurrency Conflict Resolution

    @discardableResult
    public func saveActiveDraft() async -> Bool {
        guard var current = editorState, !current.isSaving else { return false }
        current.isSaving = true
        current.validationError = nil
        editorState = current

        let nowMs = nowProvider()
        do {
            if current.isNewNote {
                let created = try await client.createNote(
                    kind: current.kind,
                    title: current.draft.title,
                    body: current.draft.body,
                    tags: current.draft.tags,
                    nowMs: nowMs
                )
                upsertLocalRecord(created)
                loadState = .loaded
                activeConflict = nil
                editorState = NotesEditorSheetState(
                    isNewNote: false,
                    kind: created.kind,
                    draft: NoteDraft(
                        noteId: created.noteId,
                        baseVersion: created.version,
                        title: created.title,
                        body: created.body,
                        tags: created.tags,
                        updatedAtMs: created.updatedAtMs,
                        dirty: false
                    ),
                    mode: current.mode
                )
                bannerMessage = "Created \"\(created.title)\"."
                return true
            } else {
                let saved = try await client.saveNote(
                    noteId: current.draft.noteId,
                    expectedVersion: current.draft.baseVersion,
                    title: current.draft.title,
                    body: current.draft.body,
                    tags: current.draft.tags,
                    nowMs: nowMs
                )
                upsertLocalRecord(saved)
                loadState = .loaded
                activeConflict = nil
                editorState = NotesEditorSheetState(
                    isNewNote: false,
                    kind: saved.kind,
                    draft: NoteDraft(
                        noteId: saved.noteId,
                        baseVersion: saved.version,
                        title: saved.title,
                        body: saved.body,
                        tags: saved.tags,
                        updatedAtMs: saved.updatedAtMs,
                        dirty: false
                    ),
                    mode: current.mode
                )
                bannerMessage = "Saved v\(saved.version)."
                return true
            }
        } catch let error as NotesDomainError {
            editorState?.isSaving = false
            switch error {
            case .revisionConflict(let noteId, let expectedVersion, let actualVersion):
                if let latestCatalog = try? await client.loadCatalog() {
                    records = latestCatalog
                }
                let remote = records.first(where: { $0.noteId == noteId })
                activeConflict = NoteConflict(
                    noteId: noteId,
                    baseVersion: expectedVersion,
                    remoteVersion: remote?.version ?? actualVersion,
                    localTitle: current.draft.title,
                    localBody: current.draft.body,
                    localTags: NotesValidation.normalizeTagsLossy(current.draft.tags),
                    remoteTitle: remote?.title ?? current.draft.title,
                    remoteBody: remote?.body ?? "",
                    remoteTags: remote?.tags ?? []
                )
                editorState?.validationError = nil
            case .offline:
                loadState = .offline(error.localizedDescription)
                editorState?.validationError = error.localizedDescription
            default:
                editorState?.validationError = error.localizedDescription
            }
            return false
        } catch {
            editorState?.isSaving = false
            editorState?.validationError = error.localizedDescription
            return false
        }
    }

    @discardableResult
    public func resolveConflict(_ strategy: NoteConflictResolution) async -> NoteConflictOutcome? {
        guard let conflict = activeConflict, !isResolvingConflict else { return nil }
        isResolvingConflict = true
        defer { isResolvingConflict = false }

        let localTitle: String
        let localBody: String
        let localTags: [String]
        if let draft = editorState?.draft, draft.noteId == conflict.noteId {
            localTitle = draft.title
            localBody = draft.body
            localTags = draft.tags
        } else {
            localTitle = conflict.localTitle
            localBody = conflict.localBody
            localTags = conflict.localTags
        }

        do {
            let outcome = try await client.resolveConflict(
                noteId: conflict.noteId,
                strategy: strategy,
                localTitle: localTitle,
                localBody: localBody,
                localTags: localTags,
                nowMs: nowProvider()
            )
            lastConflictOutcome = outcome
            activeConflict = nil
            loadState = .loaded

            if let updated = outcome.updatedRecord {
                upsertLocalRecord(updated)
            }
            if let copy = outcome.createdCopy {
                upsertLocalRecord(copy)
            }

            switch strategy {
            case .keepLocal:
                if let updated = outcome.updatedRecord, let mode = editorState?.mode {
                    editorState = NotesEditorSheetState(
                        isNewNote: false,
                        kind: updated.kind,
                        draft: NoteDraft(
                            noteId: updated.noteId,
                            baseVersion: updated.version,
                            title: updated.title,
                            body: updated.body,
                            tags: updated.tags,
                            updatedAtMs: updated.updatedAtMs,
                            dirty: false
                        ),
                        mode: mode
                    )
                }
                bannerMessage = "Kept local edits at v\(outcome.updatedRecord?.version ?? (conflict.remoteVersion + 1))."

            case .keepRemote:
                if let remote = outcome.updatedRecord, let mode = editorState?.mode {
                    editorState = NotesEditorSheetState(
                        isNewNote: false,
                        kind: remote.kind,
                        draft: NoteDraft(
                            noteId: remote.noteId,
                            baseVersion: remote.version,
                            title: remote.title,
                            body: remote.body,
                            tags: remote.tags,
                            updatedAtMs: remote.updatedAtMs,
                            dirty: false
                        ),
                        mode: mode
                    )
                }
                bannerMessage = "Loaded remote v\(outcome.updatedRecord?.version ?? conflict.remoteVersion)."

            case .saveAsCopy:
                if let copy = outcome.createdCopy, let mode = editorState?.mode {
                    editorState = NotesEditorSheetState(
                        isNewNote: false,
                        kind: copy.kind,
                        draft: NoteDraft(
                            noteId: copy.noteId,
                            baseVersion: copy.version,
                            title: copy.title,
                            body: copy.body,
                            tags: copy.tags,
                            updatedAtMs: copy.updatedAtMs,
                            dirty: false
                        ),
                        mode: mode
                    )
                }
                bannerMessage = "Saved local draft as \"\(outcome.copyTitle ?? "Copy")\"."
            }
            return outcome
        } catch let error as NotesDomainError {
            if case .offline = error {
                loadState = .offline(error.localizedDescription)
            }
            editorState?.validationError = error.localizedDescription
            return nil
        } catch {
            editorState?.validationError = error.localizedDescription
            return nil
        }
    }

    @discardableResult
    public func deleteNote(noteId: String) async -> Bool {
        do {
            try await client.deleteNote(noteId: noteId)
            records.removeAll { $0.noteId == noteId }
            if editorState?.draft.noteId == noteId {
                editorState = nil
            }
            if activeConflict?.noteId == noteId {
                activeConflict = nil
            }
            bannerMessage = "Deleted note."
            return true
        } catch let error as NotesDomainError {
            if case .offline = error {
                loadState = .offline(error.localizedDescription)
            }
            editorState?.validationError = error.localizedDescription
            return false
        } catch {
            editorState?.validationError = error.localizedDescription
            return false
        }
    }

    /// Applies an incoming remote note update and flags conflict immediately if a dirty draft diverged.
    public func receiveRemoteNote(_ record: NoteRecord) async {
        let persisted = (try? await client.upsertRemoteNote(record)) ?? record
        upsertLocalRecord(persisted)

        guard let current = editorState,
              !current.isNewNote,
              current.draft.noteId == persisted.noteId,
              current.draft.dirty,
              persisted.version > current.draft.baseVersion
        else {
            return
        }

        let differs = current.draft.title != persisted.title
            || current.draft.body != persisted.body
            || current.draft.tags != persisted.tags
        if differs {
            // Prime conflict state on the client via optimistic concurrency check if needed.
            _ = try? await client.saveNote(
                noteId: persisted.noteId,
                expectedVersion: current.draft.baseVersion,
                title: current.draft.title,
                body: current.draft.body,
                tags: current.draft.tags,
                nowMs: nowProvider()
            )
            activeConflict = NoteConflict(
                noteId: persisted.noteId,
                baseVersion: current.draft.baseVersion,
                remoteVersion: persisted.version,
                localTitle: current.draft.title,
                localBody: current.draft.body,
                localTags: current.draft.tags,
                remoteTitle: persisted.title,
                remoteBody: persisted.body,
                remoteTags: persisted.tags
            )
        }
    }

    private func upsertLocalRecord(_ record: NoteRecord) {
        if let index = records.firstIndex(where: { $0.noteId == record.noteId }) {
            records[index] = record
        } else {
            records.append(record)
        }
    }
}
