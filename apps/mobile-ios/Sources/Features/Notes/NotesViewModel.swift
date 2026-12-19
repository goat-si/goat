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
    public private(set) var isResolvingConflictNoteId: String?
    public private(set) var isDeletingNoteId: String?
    public private(set) var pendingDeleteConfirmation: PendingNoteDeleteConfirmation?
    public private(set) var isDiscardDraftPromptPresented: Bool = false

    private var catalogEpoch: UInt64 = 0
    private var activeLoadTask: Task<Void, Never>?

    public var hasUnsavedDraftChanges: Bool {
        editorState?.draft.dirty == true
    }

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

    public func scheduleLoad() {
        activeLoadTask?.cancel()
        activeLoadTask = Task { [weak self] in
            await self?.load()
        }
    }

    public func load() async {
        guard !Task.isCancelled else { return }
        catalogEpoch &+= 1
        let expectedEpoch = catalogEpoch
        let previousLoadState = loadState
        loadState = .loading
        bannerMessage = nil
        do {
            let loaded = try await client.loadCatalog()
            guard !Task.isCancelled, expectedEpoch == catalogEpoch else {
                if case .loading = loadState {
                    loadState = records.isEmpty ? previousLoadState : .loaded
                }
                return
            }
            records = loaded
            loadState = .loaded
        } catch is CancellationError {
            if case .loading = loadState {
                loadState = records.isEmpty ? previousLoadState : .loaded
            }
            return
        } catch let error as NotesDomainError {
            guard !Task.isCancelled, expectedEpoch == catalogEpoch else {
                if case .loading = loadState {
                    loadState = records.isEmpty ? previousLoadState : .loaded
                }
                return
            }
            if case .offline = error {
                loadState = .offline(error.localizedDescription)
            } else {
                loadState = .failed(error.localizedDescription)
            }
        } catch {
            guard !Task.isCancelled, expectedEpoch == catalogEpoch else {
                if case .loading = loadState {
                    loadState = records.isEmpty ? previousLoadState : .loaded
                }
                return
            }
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
        pendingDeleteConfirmation = nil
        isDiscardDraftPromptPresented = false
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
        pendingDeleteConfirmation = nil
        isDiscardDraftPromptPresented = false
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

    /// Requests closing the editor; prompts before discarding if the active draft has unsaved changes.
    /// Returns `true` when closed immediately, or `false` when blocked by the unsaved-draft guard.
    @discardableResult
    public func requestCloseEditor() -> Bool {
        if hasUnsavedDraftChanges {
            isDiscardDraftPromptPresented = true
            return false
        }
        closeEditor()
        return true
    }

    public func cancelDiscardDraftPrompt() {
        isDiscardDraftPromptPresented = false
    }

    public func confirmDiscardDraftAndClose() {
        isDiscardDraftPromptPresented = false
        closeEditor()
    }

    public func closeEditor() {
        editorState = nil
        activeConflict = nil
        pendingDeleteConfirmation = nil
        isDiscardDraftPromptPresented = false
    }

    public func requestDeleteConfirmation(for noteId: String) {
        let trimmed = noteId.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        if editorState?.draft.noteId == trimmed, hasUnsavedDraftChanges {
            let guardMessage = "Save or discard unsaved draft changes before deleting this note."
            editorState?.validationError = guardMessage
            bannerMessage = guardMessage
            pendingDeleteConfirmation = nil
            return
        }
        if let record = records.first(where: { $0.noteId == trimmed }) {
            pendingDeleteConfirmation = PendingNoteDeleteConfirmation(
                noteId: record.noteId,
                title: record.title,
                version: record.version
            )
        } else if let draft = editorState?.draft, draft.noteId == trimmed {
            pendingDeleteConfirmation = PendingNoteDeleteConfirmation(
                noteId: draft.noteId,
                title: draft.title.isEmpty ? trimmed : draft.title,
                version: draft.baseVersion
            )
        }
    }

    public func cancelDeleteConfirmation() {
        pendingDeleteConfirmation = nil
    }

    @discardableResult
    public func confirmPendingDelete() async -> Bool {
        guard let target = pendingDeleteConfirmation else { return false }
        return await confirmDelete(target: target)
    }

    /// Executes a confirmed delete bound to a synchronously captured target, enforcing dirty-draft protection
    /// and atomic revision verification so unsaved edits or newer remote revisions are never silently deleted.
    @discardableResult
    public func confirmDelete(target: PendingNoteDeleteConfirmation) async -> Bool {
        if pendingDeleteConfirmation?.noteId == target.noteId {
            pendingDeleteConfirmation = nil
        }
        if editorState?.draft.noteId == target.noteId, hasUnsavedDraftChanges {
            let guardMessage = "Save or discard unsaved draft changes before deleting this note."
            editorState?.validationError = guardMessage
            bannerMessage = guardMessage
            return false
        }
        guard let currentRecord = records.first(where: { $0.noteId == target.noteId }) else {
            let err = NotesDomainError.notFound(noteId: target.noteId)
            editorState?.validationError = err.localizedDescription
            bannerMessage = err.localizedDescription
            return false
        }
        guard currentRecord.version == target.version else {
            let err = NotesDomainError.revisionConflict(
                noteId: target.noteId,
                expectedVersion: target.version,
                actualVersion: currentRecord.version
            )
            editorState?.validationError = err.localizedDescription
            bannerMessage = err.localizedDescription
            return false
        }
        return await deleteNote(noteId: target.noteId, expectedVersion: target.version)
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
        let submittedSessionId = current.editorSessionId
        let submittedIsNew = current.isNewNote
        let submittedNoteId = current.draft.noteId
        let submittedTitle = current.draft.title
        let submittedBody = current.draft.body
        let submittedTags = current.draft.tags
        do {
            if submittedIsNew {
                let created = try await client.createNote(
                    kind: current.kind,
                    title: submittedTitle,
                    body: submittedBody,
                    tags: submittedTags,
                    nowMs: nowMs
                )
                catalogEpoch &+= 1
                upsertLocalRecord(created)
                loadState = .loaded
                activeConflict = nil
                reconcileEditorAfterSave(
                    committed: created,
                    submittedSessionId: submittedSessionId,
                    wasNewNote: true,
                    originalNoteId: submittedNoteId,
                    submittedTitle: submittedTitle,
                    submittedBody: submittedBody,
                    submittedTags: submittedTags
                )
                bannerMessage = "Created \"\(created.title)\"."
                return true
            } else {
                let saved = try await client.saveNote(
                    noteId: submittedNoteId,
                    expectedVersion: current.draft.baseVersion,
                    title: submittedTitle,
                    body: submittedBody,
                    tags: submittedTags,
                    nowMs: nowMs
                )
                catalogEpoch &+= 1
                upsertLocalRecord(saved)
                loadState = .loaded
                activeConflict = nil
                reconcileEditorAfterSave(
                    committed: saved,
                    submittedSessionId: submittedSessionId,
                    wasNewNote: false,
                    originalNoteId: submittedNoteId,
                    submittedTitle: submittedTitle,
                    submittedBody: submittedBody,
                    submittedTags: submittedTags
                )
                bannerMessage = "Saved v\(saved.version)."
                return true
            }
        } catch is CancellationError {
            if editorState?.editorSessionId == submittedSessionId {
                editorState?.isSaving = false
            }
            return false
        } catch let error as NotesDomainError {
            if editorState?.editorSessionId == submittedSessionId {
                editorState?.isSaving = false
            }
            switch error {
            case .revisionConflict(let noteId, let expectedVersion, let actualVersion):
                let preRefreshEpoch = catalogEpoch
                do {
                    let latestCatalog = try await client.loadCatalog()
                    guard !Task.isCancelled else { return false }
                    if preRefreshEpoch == catalogEpoch {
                        records = latestCatalog
                    } else {
                        // Never downgrade a newer remote revision received while conflict refresh was in flight.
                        for candidate in latestCatalog {
                            if let existing = records.first(where: { $0.noteId == candidate.noteId }),
                               existing.version > candidate.version
                            {
                                continue
                            }
                            upsertLocalRecord(candidate)
                        }
                    }
                } catch is CancellationError {
                    return false
                } catch {
                    // Fall back to already loaded records if refresh fails.
                }
                guard editorState?.editorSessionId == submittedSessionId else { return false }
                guard let remote = records.first(where: { $0.noteId == noteId }),
                      remote.version >= actualVersion
                else {
                    let message = "Remote note advanced to v\(actualVersion), but the latest remote revision could not be loaded. Refresh before resolving."
                    editorState?.validationError = message
                    bannerMessage = message
                    return false
                }
                let liveDraft = editorState?.draft
                let conflict = NoteConflict(
                    noteId: noteId,
                    baseVersion: expectedVersion,
                    remoteVersion: remote.version,
                    localTitle: liveDraft?.title ?? submittedTitle,
                    localBody: liveDraft?.body ?? submittedBody,
                    localTags: NotesValidation.normalizeTagsLossy(liveDraft?.tags ?? submittedTags),
                    remoteTitle: remote.title,
                    remoteBody: remote.body,
                    remoteTags: remote.tags
                )
                await client.recordRemoteConflict(conflict)
                guard !Task.isCancelled, editorState?.editorSessionId == submittedSessionId else { return false }
                activeConflict = conflict
                editorState?.validationError = nil
            case .offline:
                loadState = .offline(error.localizedDescription)
                if editorState?.editorSessionId == submittedSessionId {
                    editorState?.validationError = error.localizedDescription
                }
            default:
                if editorState?.editorSessionId == submittedSessionId {
                    editorState?.validationError = error.localizedDescription
                }
            }
            return false
        } catch {
            if editorState?.editorSessionId == submittedSessionId {
                editorState?.isSaving = false
                editorState?.validationError = error.localizedDescription
            }
            return false
        }
    }

    @discardableResult
    public func resolveConflict(_ strategy: NoteConflictResolution) async -> NoteConflictOutcome? {
        guard let conflict = activeConflict, !isResolvingConflict else { return nil }
        isResolvingConflict = true
        isResolvingConflictNoteId = conflict.noteId
        defer {
            isResolvingConflict = false
            if isResolvingConflictNoteId == conflict.noteId {
                isResolvingConflictNoteId = nil
            }
        }

        let submittedSessionId = editorState?.draft.noteId == conflict.noteId ? editorState?.editorSessionId : nil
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
                expectedRemoteVersion: conflict.remoteVersion,
                nowMs: nowProvider()
            )
            guard !Task.isCancelled else { return nil }
            lastConflictOutcome = outcome
            if activeConflict?.noteId == conflict.noteId {
                activeConflict = nil
            }
            loadState = .loaded
            catalogEpoch &+= 1

            if let updated = outcome.updatedRecord {
                upsertLocalRecord(updated)
            }
            if let copy = outcome.createdCopy {
                upsertLocalRecord(copy)
            }

            let editorStillMatches = submittedSessionId != nil
                && editorState?.editorSessionId == submittedSessionId
                && editorState?.draft.noteId == conflict.noteId

            switch strategy {
            case .keepLocal:
                if editorStillMatches, let updated = outcome.updatedRecord, let live = editorState {
                    let liveTags = NotesValidation.normalizeTagsLossy(live.draft.tags)
                    let sentTags = NotesValidation.normalizeTagsLossy(localTags)
                    let editedInFlight = live.draft.title != localTitle
                        || live.draft.body != localBody
                        || liveTags != sentTags
                    editorState = NotesEditorSheetState(
                        editorSessionId: live.editorSessionId,
                        isNewNote: false,
                        kind: updated.kind,
                        draft: NoteDraft(
                            noteId: updated.noteId,
                            baseVersion: updated.version,
                            title: editedInFlight ? live.draft.title : updated.title,
                            body: editedInFlight ? live.draft.body : updated.body,
                            tags: editedInFlight ? live.draft.tags : updated.tags,
                            updatedAtMs: editedInFlight ? live.draft.updatedAtMs : updated.updatedAtMs,
                            dirty: editedInFlight
                        ),
                        mode: live.mode,
                        tagInput: editedInFlight ? live.tagInput : ""
                    )
                }
                bannerMessage = "Kept local edits at v\(outcome.updatedRecord?.version ?? (conflict.remoteVersion + 1))."

            case .keepRemote:
                if editorStillMatches, let remote = outcome.updatedRecord, let live = editorState {
                    let liveTags = NotesValidation.normalizeTagsLossy(live.draft.tags)
                    let sentTags = NotesValidation.normalizeTagsLossy(localTags)
                    let editedInFlight = live.draft.title != localTitle
                        || live.draft.body != localBody
                        || liveTags != sentTags
                    editorState = NotesEditorSheetState(
                        editorSessionId: live.editorSessionId,
                        isNewNote: false,
                        kind: remote.kind,
                        draft: NoteDraft(
                            noteId: remote.noteId,
                            baseVersion: remote.version,
                            title: editedInFlight ? live.draft.title : remote.title,
                            body: editedInFlight ? live.draft.body : remote.body,
                            tags: editedInFlight ? live.draft.tags : remote.tags,
                            updatedAtMs: editedInFlight ? live.draft.updatedAtMs : remote.updatedAtMs,
                            dirty: editedInFlight
                        ),
                        mode: live.mode,
                        tagInput: editedInFlight ? live.tagInput : ""
                    )
                    bannerMessage = editedInFlight
                        ? "Loaded remote v\(remote.version); your unsaved edits were preserved in the editor."
                        : "Loaded remote v\(remote.version)."
                } else {
                    bannerMessage = "Loaded remote v\(outcome.updatedRecord?.version ?? conflict.remoteVersion)."
                }

            case .saveAsCopy:
                if editorStillMatches, let copy = outcome.createdCopy, let live = editorState {
                    let liveTags = NotesValidation.normalizeTagsLossy(live.draft.tags)
                    let sentTags = NotesValidation.normalizeTagsLossy(localTags)
                    let editedInFlight = live.draft.title != localTitle
                        || live.draft.body != localBody
                        || liveTags != sentTags
                    if editedInFlight {
                        editorState = NotesEditorSheetState(
                            editorSessionId: live.editorSessionId,
                            isNewNote: false,
                            kind: live.kind,
                            draft: NoteDraft(
                                noteId: live.draft.noteId,
                                baseVersion: live.draft.baseVersion,
                                title: live.draft.title,
                                body: live.draft.body,
                                tags: live.draft.tags,
                                updatedAtMs: live.draft.updatedAtMs,
                                dirty: true
                            ),
                            mode: live.mode,
                            tagInput: live.tagInput
                        )
                        bannerMessage = "Saved copy \"\(outcome.copyTitle ?? "Copy")\"; your newer unsaved edits remain in the editor."
                    } else {
                        editorState = NotesEditorSheetState(
                            editorSessionId: live.editorSessionId,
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
                            mode: live.mode
                        )
                        bannerMessage = "Saved local draft as \"\(outcome.copyTitle ?? "Copy")\"."
                    }
                } else {
                    bannerMessage = "Saved local draft as \"\(outcome.copyTitle ?? "Copy")\"."
                }
            }
            return outcome
        } catch is CancellationError {
            return nil
        } catch let error as NotesDomainError {
            var displayError = error.localizedDescription
            if case .revisionConflict(let noteId, _, let actualVersion) = error {
                // Refresh latest remote revision into the UI and require actual v3+ content before registering conflict.
                let preRefreshEpoch = catalogEpoch
                do {
                    let latestCatalog = try await client.loadCatalog()
                    guard !Task.isCancelled else { return nil }
                    if preRefreshEpoch == catalogEpoch {
                        records = latestCatalog
                    } else {
                        for candidate in latestCatalog {
                            if let existing = records.first(where: { $0.noteId == candidate.noteId }),
                               existing.version > candidate.version
                            {
                                continue
                            }
                            upsertLocalRecord(candidate)
                        }
                    }
                } catch is CancellationError {
                    return nil
                } catch {
                    // Do not fabricate a conflict claiming actualVersion using stale local records.
                }
                let stillSameConflictContext = submittedSessionId == nil
                    ? activeConflict?.noteId == noteId
                    : (editorState?.editorSessionId == submittedSessionId && editorState?.draft.noteId == noteId)
                if let remote = records.first(where: { $0.noteId == noteId }),
                   remote.version >= actualVersion,
                   stillSameConflictContext
                {
                    let refreshedConflict = NoteConflict(
                        noteId: noteId,
                        baseVersion: conflict.baseVersion,
                        remoteVersion: remote.version,
                        localTitle: localTitle,
                        localBody: localBody,
                        localTags: NotesValidation.normalizeTagsLossy(localTags),
                        remoteTitle: remote.title,
                        remoteBody: remote.body,
                        remoteTags: remote.tags
                    )
                    await client.recordRemoteConflict(refreshedConflict)
                    let stillMatchesAfterRecord = !Task.isCancelled && (submittedSessionId == nil
                        ? activeConflict?.noteId == noteId
                        : (editorState?.editorSessionId == submittedSessionId && editorState?.draft.noteId == noteId))
                    if stillMatchesAfterRecord {
                        activeConflict = refreshedConflict
                    }
                } else {
                    displayError = "Remote note advanced to v\(actualVersion), but the latest remote revision could not be loaded. Refresh before resolving."
                }
            } else if case .offline = error {
                loadState = .offline(error.localizedDescription)
            }
            if submittedSessionId == nil || editorState?.editorSessionId == submittedSessionId {
                editorState?.validationError = displayError
            }
            bannerMessage = displayError
            return nil
        } catch {
            if submittedSessionId == nil || editorState?.editorSessionId == submittedSessionId {
                editorState?.validationError = error.localizedDescription
            }
            return nil
        }
    }

    @discardableResult
    public func deleteNote(noteId: String, expectedVersion: UInt64? = nil) async -> Bool {
        isDeletingNoteId = noteId
        defer {
            if isDeletingNoteId == noteId {
                isDeletingNoteId = nil
            }
        }
        do {
            try await client.deleteNote(noteId: noteId, expectedVersion: expectedVersion)
            guard !Task.isCancelled else { return false }
            catalogEpoch &+= 1
            records.removeAll { $0.noteId == noteId }
            if let live = editorState, live.draft.noteId == noteId {
                if live.draft.dirty {
                    // Never silently discard edits typed while deletion was in flight: preserve as an unsaved new draft.
                    editorState = NotesEditorSheetState(
                        editorSessionId: live.editorSessionId,
                        isNewNote: true,
                        kind: live.kind,
                        draft: NoteDraft(
                            noteId: "",
                            baseVersion: 0,
                            title: live.draft.title,
                            body: live.draft.body,
                            tags: live.draft.tags,
                            updatedAtMs: live.draft.updatedAtMs,
                            dirty: true
                        ),
                        mode: live.mode,
                        tagInput: live.tagInput,
                        isSaving: false,
                        validationError: "Original note was deleted; your unsaved edits were preserved as a new draft."
                    )
                } else {
                    editorState = nil
                }
            }
            if activeConflict?.noteId == noteId {
                activeConflict = nil
            }
            if pendingDeleteConfirmation?.noteId == noteId {
                pendingDeleteConfirmation = nil
            }
            bannerMessage = "Deleted note."
            return true
        } catch is CancellationError {
            return false
        } catch let error as NotesDomainError {
            if case .offline = error {
                loadState = .offline(error.localizedDescription)
            }
            editorState?.validationError = error.localizedDescription
            bannerMessage = error.localizedDescription
            return false
        } catch {
            editorState?.validationError = error.localizedDescription
            bannerMessage = error.localizedDescription
            return false
        }
    }

    /// Applies an incoming remote note update and flags conflict immediately if a dirty draft diverged,
    /// without ever invoking a destructive `saveNote` overwrite RPC.
    public func receiveRemoteNote(_ record: NoteRecord) async {
        let persisted: NoteRecord
        do {
            persisted = try await client.upsertRemoteNote(record)
            guard !Task.isCancelled else { return }
        } catch is CancellationError {
            return
        } catch {
            bannerMessage = error.localizedDescription
            return
        }
        catalogEpoch &+= 1
        upsertLocalRecord(persisted)

        if let pendingDelete = pendingDeleteConfirmation,
           pendingDelete.noteId == persisted.noteId,
           pendingDelete.version != persisted.version
        {
            pendingDeleteConfirmation = nil
        }

        guard let current = editorState,
              !current.isNewNote,
              current.draft.noteId == persisted.noteId,
              persisted.version > current.draft.baseVersion
        else {
            return
        }

        // If the open draft is clean, fast-forward it to the latest remote revision.
        if !current.draft.dirty {
            editorState = NotesEditorSheetState(
                isNewNote: false,
                kind: persisted.kind,
                draft: NoteDraft(
                    noteId: persisted.noteId,
                    baseVersion: persisted.version,
                    title: persisted.title,
                    body: persisted.body,
                    tags: persisted.tags,
                    updatedAtMs: persisted.updatedAtMs,
                    dirty: false
                ),
                mode: current.mode
            )
            return
        }

        let differs = current.draft.title != persisted.title
            || current.draft.body != persisted.body
            || current.draft.tags != persisted.tags
        if differs {
            let conflict = NoteConflict(
                noteId: persisted.noteId,
                baseVersion: current.draft.baseVersion,
                remoteVersion: persisted.version,
                localTitle: current.draft.title,
                localBody: current.draft.body,
                localTags: NotesValidation.normalizeTagsLossy(current.draft.tags),
                remoteTitle: persisted.title,
                remoteBody: persisted.body,
                remoteTags: persisted.tags
            )
            await client.recordRemoteConflict(conflict)
            guard !Task.isCancelled else { return }
            activeConflict = conflict
        }
    }

    private func reconcileEditorAfterSave(
        committed: NoteRecord,
        submittedSessionId: UUID,
        wasNewNote: Bool,
        originalNoteId: String,
        submittedTitle: String,
        submittedBody: String,
        submittedTags: [String]
    ) {
        guard let live = editorState, live.editorSessionId == submittedSessionId else { return }
        let matchesSession = wasNewNote
            ? live.isNewNote
            : (!live.isNewNote && live.draft.noteId == originalNoteId)
        guard matchesSession else { return }

        let userEditedDuringSave = live.draft.title != submittedTitle
            || live.draft.body != submittedBody
            || live.draft.tags != submittedTags

        if userEditedDuringSave {
            editorState = NotesEditorSheetState(
                editorSessionId: live.editorSessionId,
                isNewNote: false,
                kind: committed.kind,
                draft: NoteDraft(
                    noteId: committed.noteId,
                    baseVersion: committed.version,
                    title: live.draft.title,
                    body: live.draft.body,
                    tags: live.draft.tags,
                    updatedAtMs: live.draft.updatedAtMs,
                    dirty: true
                ),
                mode: live.mode,
                tagInput: live.tagInput,
                isSaving: false,
                validationError: nil
            )
        } else {
            editorState = NotesEditorSheetState(
                editorSessionId: live.editorSessionId,
                isNewNote: false,
                kind: committed.kind,
                draft: NoteDraft(
                    noteId: committed.noteId,
                    baseVersion: committed.version,
                    title: committed.title,
                    body: committed.body,
                    tags: committed.tags,
                    updatedAtMs: committed.updatedAtMs,
                    dirty: false
                ),
                mode: live.mode,
                tagInput: live.tagInput,
                isSaving: false,
                validationError: nil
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
