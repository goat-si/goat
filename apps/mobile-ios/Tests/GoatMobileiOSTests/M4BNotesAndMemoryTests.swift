import Foundation
import XCTest
@testable import GoatMobileiOSCore

private final class NotesMemoryTestClock: @unchecked Sendable {
    private let lock = NSLock()
    private var currentMs: UInt64

    init(startMs: UInt64 = 1_766_100_000_000) {
        self.currentMs = startMs
    }

    func next(step: UInt64 = 1_000) -> UInt64 {
        lock.withLock {
            let value = currentMs
            currentMs &+= step
            return value
        }
    }
}

final class M4BNotesAndMemoryTests: XCTestCase {

    // MARK: - Notes Domain Tests

    @MainActor
    func testNotesFilteringOrderingSearchTagsKindAndPinned() async {
        let clock = NotesMemoryTestClock()
        let records = [
            NoteRecord(
                noteId: "note-b",
                kind: .note,
                title: "Beta Sync Plan",
                body: "Details about relay fallback.",
                tags: ["Network", "ios"],
                pinned: false,
                version: 1,
                updatedAtMs: 2_000
            ),
            NoteRecord(
                noteId: "art-a",
                kind: .artifact,
                title: "Cutover Schema Artifact",
                body: "SQLite WAL quiesce table.",
                tags: ["ios", "sqlite"],
                pinned: true,
                version: 3,
                updatedAtMs: 1_000
            ),
            NoteRecord(
                noteId: "note-a",
                kind: .note,
                title: "Alpha Architecture",
                body: "Markdown notes reducer.",
                tags: ["ios"],
                pinned: false,
                version: 2,
                updatedAtMs: 2_000
            ),
        ]
        let client = PreviewNotesClient(records: records)
        let vm = NotesViewModel(client: client, nowProvider: { clock.next() })

        await vm.load()
        XCTAssertEqual(vm.loadState, .loaded)

        // Deterministic sort: pinned first, then updatedAtMs desc, then noteId asc
        XCTAssertEqual(vm.filteredNotes.map(\.noteId), ["art-a", "note-a", "note-b"])
        XCTAssertEqual(vm.allTags, ["ios", "network", "sqlite"])

        // Pinned-only filter
        vm.setPinnedOnly(true)
        XCTAssertEqual(vm.filteredNotes.map(\.noteId), ["art-a"])
        vm.setPinnedOnly(false)

        // Kind filter
        vm.setKindFilter(.note)
        XCTAssertEqual(vm.filteredNotes.map(\.noteId), ["note-a", "note-b"])
        vm.setKindFilter(.artifact)
        XCTAssertEqual(vm.filteredNotes.map(\.noteId), ["art-a"])
        vm.setKindFilter(nil)

        // Tag + query intersection
        vm.toggleTagFilter("ios")
        vm.toggleTagFilter("network")
        XCTAssertEqual(vm.filteredNotes.map(\.noteId), ["note-b"])

        vm.clearFilters()
        vm.setQuery("quiesce")
        XCTAssertEqual(vm.filteredNotes.map(\.noteId), ["art-a"])
    }

    @MainActor
    func testNotesDraftEditAndSaveWithExpectedVersion() async {
        let clock = NotesMemoryTestClock(startMs: 5_000)
        let seed = NoteRecord(
            noteId: "note-1",
            kind: .note,
            title: "Initial Title",
            body: "Initial body",
            tags: ["ios"],
            pinned: false,
            version: 2,
            updatedAtMs: 4_000
        )
        let client = PreviewNotesClient(records: [seed])
        let vm = NotesViewModel(client: client, nowProvider: { clock.next(step: 500) })

        await vm.load()
        vm.openNote(seed)
        XCTAssertEqual(vm.editorState?.draft.baseVersion, 2)
        XCTAssertEqual(vm.editorState?.draft.dirty, false)
        XCTAssertEqual(vm.editorState?.mode, .write)

        vm.setEditorMode(.preview)
        XCTAssertEqual(vm.editorState?.mode, .preview)

        vm.updateDraft(title: "Updated Title", body: "# Updated\n\n- Verified")
        XCTAssertTrue(vm.addDraftTag("Parity"))
        XCTAssertEqual(vm.editorState?.draft.dirty, true)
        XCTAssertEqual(vm.editorState?.draft.tags, ["ios", "parity"])

        let saved = await vm.saveActiveDraft()
        XCTAssertTrue(saved)
        XCTAssertNil(vm.activeConflict)
        XCTAssertEqual(vm.editorState?.draft.baseVersion, 3)
        XCTAssertEqual(vm.editorState?.draft.dirty, false)

        let updated = vm.records.first(where: { $0.noteId == "note-1" })
        XCTAssertEqual(updated?.version, 3)
        XCTAssertEqual(updated?.title, "Updated Title")
        XCTAssertEqual(updated?.tags, ["ios", "parity"])
        XCTAssertEqual(updated?.updatedAtMs, 6_000)
    }

    @MainActor
    func testNotesConflictBannerAndAllThreeResolutionStrategies() async throws {
        let clock = NotesMemoryTestClock(startMs: 10_000)

        // 1. KeepLocal
        do {
            let base = NoteRecord(
                noteId: "note-c1",
                kind: .note,
                title: "Base Title",
                body: "Base body",
                tags: ["ios"],
                version: 3,
                updatedAtMs: 9_000
            )
            let client = PreviewNotesClient(records: [base])
            let vm = NotesViewModel(client: client, nowProvider: { clock.next() })
            await vm.load()

            vm.openNote(base)
            vm.updateDraft(title: "Local Override", body: "Local body edits")

            // Remote host bumps revision from v3 -> v4 before save
            let remote = NoteRecord(
                noteId: "note-c1",
                kind: .note,
                title: "Remote Title",
                body: "Remote body edits",
                tags: ["ios", "remote"],
                version: 4,
                updatedAtMs: 9_500
            )
            _ = try await client.upsertRemoteNote(remote)

            let saved = await vm.saveActiveDraft()
            XCTAssertFalse(saved)
            XCTAssertEqual(vm.activeConflict?.noteId, "note-c1")
            XCTAssertEqual(vm.activeConflict?.baseVersion, 3)
            XCTAssertEqual(vm.activeConflict?.remoteVersion, 4)
            XCTAssertEqual(vm.activeConflict?.localTitle, "Local Override")
            XCTAssertEqual(vm.activeConflict?.remoteTitle, "Remote Title")

            let outcome = await vm.resolveConflict(.keepLocal)
            XCTAssertEqual(outcome?.resolution, .keepLocal)
            XCTAssertNil(vm.activeConflict)
            let finalRecord = vm.records.first(where: { $0.noteId == "note-c1" })
            XCTAssertEqual(finalRecord?.version, 5)
            XCTAssertEqual(finalRecord?.title, "Local Override")
            XCTAssertEqual(vm.editorState?.draft.baseVersion, 5)
            XCTAssertEqual(vm.editorState?.draft.dirty, false)
        }

        // 2. KeepRemote
        do {
            let base = NoteRecord(
                noteId: "note-c2",
                kind: .note,
                title: "V1",
                body: "Old",
                tags: ["a"],
                version: 1,
                updatedAtMs: 1_000
            )
            let client = PreviewNotesClient(records: [base])
            let vm = NotesViewModel(client: client, nowProvider: { clock.next() })
            await vm.load()

            vm.openNote(base)
            vm.updateDraft(title: "Local Draft", body: "Discard me")

            let remote = NoteRecord(
                noteId: "note-c2",
                kind: .note,
                title: "Authoritative Remote",
                body: "Keep this remote body",
                tags: ["remote"],
                version: 2,
                updatedAtMs: 2_000
            )
            _ = try await client.upsertRemoteNote(remote)

            let savedEmptyTitle = await vm.saveActiveDraft()
        XCTAssertFalse(savedEmptyTitle)
            XCTAssertNotNil(vm.activeConflict)

            let outcome = await vm.resolveConflict(.keepRemote)
            XCTAssertEqual(outcome?.resolution, .keepRemote)
            XCTAssertNil(vm.activeConflict)
            XCTAssertEqual(vm.editorState?.draft.title, "Authoritative Remote")
            XCTAssertEqual(vm.editorState?.draft.body, "Keep this remote body")
            XCTAssertEqual(vm.editorState?.draft.baseVersion, 2)
            XCTAssertEqual(vm.editorState?.draft.dirty, false)
        }

        // 3. SaveAsCopy
        do {
            let base = NoteRecord(
                noteId: "note-c3",
                kind: .artifact,
                title: "Release Spec",
                body: "V1 spec",
                tags: ["spec"],
                version: 1,
                updatedAtMs: 1_000
            )
            let client = PreviewNotesClient(records: [base])
            let vm = NotesViewModel(client: client, nowProvider: { clock.next() })
            await vm.load()

            vm.openNote(base)
            vm.updateDraft(title: "Release Spec", body: "My divergent draft")

            let remote = NoteRecord(
                noteId: "note-c3",
                kind: .artifact,
                title: "Release Spec (Host)",
                body: "Host updated spec",
                tags: ["spec"],
                version: 2,
                updatedAtMs: 2_000
            )
            _ = try await client.upsertRemoteNote(remote)

            let savedEmptyTitle = await vm.saveActiveDraft()
        XCTAssertFalse(savedEmptyTitle)
            XCTAssertNotNil(vm.activeConflict)

            let outcome = await vm.resolveConflict(.saveAsCopy)
            XCTAssertEqual(outcome?.resolution, .saveAsCopy)
            XCTAssertEqual(outcome?.copyTitle, "Release Spec (Copy)")
            XCTAssertNotNil(outcome?.createdCopy)
            XCTAssertNil(vm.activeConflict)
            XCTAssertEqual(vm.records.count, 2)
            XCTAssertEqual(vm.records.first(where: { $0.noteId == "note-c3" })?.title, "Release Spec (Host)")
            XCTAssertEqual(vm.editorState?.draft.title, "Release Spec (Copy)")
            XCTAssertEqual(vm.editorState?.draft.body, "My divergent draft")
        }
    }

    @MainActor
    func testNotesValidationErrorsAndOfflineHandling() async {
        let clock = NotesMemoryTestClock()
        let client = PreviewNotesClient(records: [], isOffline: true)
        let vm = NotesViewModel(client: client, nowProvider: { clock.next() })

        // Offline load surfaces offline state cleanly
        await vm.load()
        if case .offline = vm.loadState {
            // Expected
        } else {
            XCTFail("Expected .offline load state, got \(vm.loadState)")
        }

        // Back online -> test empty title & invalid tag validation
        await client.setOffline(false)
        await vm.load()
        XCTAssertEqual(vm.loadState, .loaded)

        vm.openNewNote(kind: .note)
        vm.updateDraft(title: "   ", body: "Body without title")
        let savedEmptyTitle = await vm.saveActiveDraft()
        XCTAssertFalse(savedEmptyTitle)
        XCTAssertEqual(vm.editorState?.validationError, NotesDomainError.emptyTitle.localizedDescription)

        // Invalid tag with whitespace rejected
        XCTAssertFalse(vm.addDraftTag("bad tag"))
        XCTAssertNotNil(vm.editorState?.validationError)

        // Direct client validation checks
        do {
            _ = try await client.createNote(
                kind: .note,
                title: String(repeating: "a", count: MAX_NOTE_TITLE_CHARS + 1),
                body: "ok",
                tags: [],
                nowMs: clock.next()
            )
            XCTFail("Expected titleTooLong error")
        } catch let error as NotesDomainError {
            XCTAssertEqual(error, .titleTooLong(actual: MAX_NOTE_TITLE_CHARS + 1, limit: MAX_NOTE_TITLE_CHARS))
        } catch {
            XCTFail("Unexpected error: \(error)")
        }

        do {
            _ = try await client.resolveConflict(
                noteId: "nonexistent",
                strategy: .keepRemote,
                localTitle: "T",
                localBody: "B",
                localTags: [],
                nowMs: clock.next()
            )
            XCTFail("Expected conflictNotActive error")
        } catch let error as NotesDomainError {
            XCTAssertEqual(error, .conflictNotActive(noteId: "nonexistent"))
        } catch {
            XCTFail("Unexpected error: \(error)")
        }
    }

    // MARK: - Memory Domain Tests

    @MainActor
    func testMemoryBucketTabsScopeKindAndQuerySearch() async {
        let clock = NotesMemoryTestClock()
        let client = PreviewMemoryClient(entries: MemoryEntry.previewCatalog)
        let vm = MemoryViewModel(client: client, nowProvider: { clock.next() })

        await vm.load()
        XCTAssertEqual(vm.loadState, .loaded)
        XCTAssertEqual(vm.knownBotIds, ["bot-main", "bot-review"])

        // Default Shared tab shows only shared entries in updatedAtMs desc order
        XCTAssertEqual(vm.selectedBucketTab, .shared)
        XCTAssertEqual(vm.filteredEntries.map(\.entryId), ["mem-shared-01", "mem-shared-02"])

        // Filter Shared by scope + kind
        vm.setScope(.workspace)
        XCTAssertEqual(vm.filteredEntries.map(\.entryId), ["mem-shared-01"])
        vm.setKindFilter(.preference)
        XCTAssertEqual(vm.filteredEntries, [])
        vm.clearFilters()

        // Switch to Bot tab and select specific bot
        vm.selectBucketTab(.bot)
        XCTAssertEqual(vm.filteredEntries.map(\.entryId), ["mem-bot-01", "mem-bot-02"])

        vm.selectBot("bot-main")
        XCTAssertEqual(vm.filteredEntries.map(\.entryId), ["mem-bot-01"])

        vm.selectBot(nil)
        vm.setQuery("parity")
        XCTAssertEqual(vm.filteredEntries.map(\.entryId), ["mem-bot-02"])
    }

    @MainActor
    func testMemoryHonestIncompleteBannerNeverClaimsAbsenceOnEmptyResults() async {
        let clock = NotesMemoryTestClock()
        let client = PreviewMemoryClient(
            entries: [],
            incomplete: true,
            incompleteReason: "Remote index timed out after 2500ms."
        )
        let vm = MemoryViewModel(client: client, nowProvider: { clock.next() })

        await vm.load()
        XCTAssertEqual(vm.loadState, .loaded)
        XCTAssertTrue(vm.filteredEntries.isEmpty)
        XCTAssertTrue(vm.isIncompleteScan)
        XCTAssertTrue(vm.incompleteScanMessage.contains("Remote index timed out"))
        XCTAssertTrue(vm.incompleteScanMessage.contains("do not prove absence"))

        // Empty results under incomplete scan MUST NOT claim "No memory exists"
        XCTAssertEqual(vm.emptyStateTitle, "Memory scan incomplete")
        XCTAssertFalse(vm.emptyStateTitle.lowercased().contains("no memory"))

        // Once scan completes cleanly, incomplete banner clears
        await client.setIncompleteScan(false, reason: nil)
        await vm.load()
        XCTAssertFalse(vm.isIncompleteScan)
        XCTAssertEqual(vm.emptyStateTitle, "No memories in this bucket")
    }

    @MainActor
    func testMemoryReadOnlyGuardEditDeleteQueueUndoToastAndFlush() async {
        let clock = NotesMemoryTestClock(startMs: 20_000)
        let client = PreviewMemoryClient(entries: MemoryEntry.previewCatalog)
        let vm = MemoryViewModel(client: client, nowProvider: { clock.next(step: 100) })

        await vm.load()
        guard let readOnlyEntry = vm.entries.first(where: { $0.readOnly }),
              let writableShared = vm.entries.first(where: { !$0.readOnly && $0.bucket.isShared }),
              let writableBot = vm.entries.first(where: { $0.entryId == "mem-bot-01" })
        else {
            return XCTFail("Missing expected preview memory entries")
        }

        // Read-only entry rejects both edit and delete cleanly
        vm.beginEdit(for: readOnlyEntry)
        XCTAssertNil(vm.activeEditDraft)
        XCTAssertEqual(
            vm.actionErrorMessage,
            MemoryDomainError.readOnlyEntry(entryId: readOnlyEntry.entryId).localizedDescription
        )

        let deletedReadOnly = await vm.queueDelete(for: readOnlyEntry)
        XCTAssertNil(deletedReadOnly)
        XCTAssertTrue(vm.pendingMutations.isEmpty)

        // Queue delete + Undo Toast cleanly cancels the queued mutation
        let queuedDelete = await vm.queueDelete(for: writableShared, reason: "Outdated")
        XCTAssertNotNil(queuedDelete)
        XCTAssertEqual(vm.pendingQueueCount, 1)
        XCTAssertEqual(vm.undoToast?.mutationId, queuedDelete?.mutationId)
        XCTAssertEqual(vm.undoToast?.isDelete, true)

        let didUndo = await vm.undoLastMutation()
        XCTAssertTrue(didUndo)
        XCTAssertEqual(vm.pendingQueueCount, 0)
        XCTAssertNil(vm.undoToast)
        if let mutationId = queuedDelete?.mutationId {
            let stored = await client.mutation(id: mutationId)
            XCTAssertEqual(stored?.status, .cancelled)
        }

        // Queue an edit on writableShared and a delete on writableBot, then flush both
        vm.beginEdit(for: writableShared)
        XCTAssertNotNil(vm.activeEditDraft)
        vm.activeEditDraft?.title = "Prefer structured status reports"
        vm.activeEditDraft?.content = "Always report file paths and verification results."
        vm.activeEditDraft?.tagsText = "workflow, Quality"
        let submittedEdit = await vm.submitActiveEdit()
        XCTAssertTrue(submittedEdit)
        XCTAssertNil(vm.activeEditDraft)

        let queuedBotDelete = await vm.queueDelete(for: writableBot, reason: "Replaced host")
        XCTAssertNotNil(queuedBotDelete)
        XCTAssertEqual(vm.pendingQueueCount, 2)

        let committed = await vm.flushPendingMutations()
        XCTAssertEqual(committed, 2)
        XCTAssertEqual(vm.pendingQueueCount, 0)
        XCTAssertNil(vm.undoToast)

        let edited = vm.entries.first(where: { $0.entryId == writableShared.entryId })
        XCTAssertEqual(edited?.title, "Prefer structured status reports")
        XCTAssertEqual(edited?.tags, ["quality", "workflow"])
        XCTAssertNotEqual(edited?.revision, writableShared.revision)
        XCTAssertNil(vm.entries.first(where: { $0.entryId == writableBot.entryId }))
    }

    @MainActor
    func testMemoryRevisionConflictAndOfflineHandling() async {
        let clock = NotesMemoryTestClock(startMs: 30_000)
        let entry = MemoryEntry(
            entryId: "mem-conflict-1",
            bucket: .shared,
            scope: .workspace,
            kind: .fact,
            title: "Original Fact",
            content: "Revision 1 content",
            tags: ["sync"],
            revision: "rev-001",
            updatedAtMs: 25_000,
            readOnly: false
        )
        let client = PreviewMemoryClient(entries: [entry])
        let vm = MemoryViewModel(client: client, nowProvider: { clock.next() })
        await vm.load()

        // Queue edit against rev-001
        let queued = await vm.queueEdit(
            entryId: entry.entryId,
            expectedRevision: "rev-001",
            title: "Local Edit",
            content: "Local updated content",
            tags: ["sync"]
        )
        XCTAssertNotNil(queued)

        // Remote updates the entry to rev-002 before flush
        await client.upsertRemoteEntry(
            MemoryEntry(
                entryId: entry.entryId,
                bucket: .shared,
                scope: .workspace,
                kind: .fact,
                title: "Remote Fact",
                content: "Remote revision 2 content",
                tags: ["sync"],
                revision: "rev-002",
                updatedAtMs: 29_000,
                readOnly: false
            )
        )

        let committed = await vm.flushPendingMutations()
        XCTAssertEqual(committed, 0)
        XCTAssertEqual(vm.conflictedMutations.count, 1)
        XCTAssertEqual(vm.conflictedMutations.first?.status, .conflict(actualRevision: "rev-002"))
        XCTAssertNotNil(vm.actionErrorMessage)

        // Offline check
        await client.setOffline(true)
        await vm.load()
        if case .offline = vm.loadState {
            // Expected
        } else {
            XCTFail("Expected .offline load state, got \(vm.loadState)")
        }
    }
}
