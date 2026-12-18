package si.goat.mobile.features

import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test
import si.goat.mobile.features.memory.MAX_MEMORY_CONTENT_BYTES
import si.goat.mobile.features.memory.MAX_MUTATION_QUEUE
import si.goat.mobile.features.memory.MemoryBucket
import si.goat.mobile.features.memory.MemoryBucketTab
import si.goat.mobile.features.memory.MemoryClient
import si.goat.mobile.features.memory.MemoryDomainError
import si.goat.mobile.features.memory.MemoryEntry
import si.goat.mobile.features.memory.MemoryEntryKind
import si.goat.mobile.features.memory.MemoryLoadState
import si.goat.mobile.features.memory.MemoryMutationStatus
import si.goat.mobile.features.memory.MemoryScope
import si.goat.mobile.features.memory.MemoryViewModel
import si.goat.mobile.features.memory.PreviewMemoryClient
import si.goat.mobile.features.notes.MAX_NOTE_BODY_BYTES
import si.goat.mobile.features.notes.MAX_NOTE_TITLE_CHARS
import si.goat.mobile.features.notes.NotesClient
import si.goat.mobile.features.notes.NoteConflictResolution
import si.goat.mobile.features.notes.NoteEditorMode
import si.goat.mobile.features.notes.NoteItemKind
import si.goat.mobile.features.notes.NoteRecord
import si.goat.mobile.features.notes.NotesDomainError
import si.goat.mobile.features.notes.NotesLoadState
import si.goat.mobile.features.notes.NotesViewModel
import si.goat.mobile.features.notes.PreviewNotesClient

private class NotesMemoryTestClock(startMs: Long = 1_766_100_000_000L) {
    private val currentMs = AtomicLong(startMs)
    fun next(step: Long = 1_000L): Long = currentMs.getAndAdd(step)
}

@OptIn(ExperimentalCoroutinesApi::class)
class M4BNotesAndMemoryTests {

    // MARK: - Notes Domain Tests

    @Test
    fun testNotesFilteringOrderingSearchTagsKindAndPinned() = runTest(UnconfinedTestDispatcher()) {
        val clock = NotesMemoryTestClock()
        val records = listOf(
            NoteRecord(
                noteId = "note-b", kind = NoteItemKind.NOTE, title = "Beta Sync Plan",
                body = "Details about relay fallback.", tags = listOf("Network", "ios"),
                pinned = false, version = 1L, updatedAtMs = 2_000L,
            ),
            NoteRecord(
                noteId = "art-a", kind = NoteItemKind.ARTIFACT, title = "Cutover Schema Artifact",
                body = "SQLite WAL quiesce table.", tags = listOf("ios", "sqlite"),
                pinned = true, version = 3L, updatedAtMs = 1_000L,
            ),
            NoteRecord(
                noteId = "note-a", kind = NoteItemKind.NOTE, title = "Alpha Architecture",
                body = "Markdown notes reducer.", tags = listOf("ios"),
                pinned = false, version = 2L, updatedAtMs = 2_000L,
            ),
        )
        val client = PreviewNotesClient(records = records)
        val vm = NotesViewModel(client = client, nowProvider = { clock.next() })

        vm.load()
        assertEquals(NotesLoadState.Loaded, vm.uiState.value.loadState)

        // Deterministic sort: pinned first, then updatedAtMs desc, then noteId asc
        assertEquals(listOf("art-a", "note-a", "note-b"), vm.uiState.value.filteredNotes.map { it.noteId })
        assertEquals(listOf("ios", "network", "sqlite"), vm.uiState.value.allTags)

        vm.setPinnedOnly(true)
        assertEquals(listOf("art-a"), vm.uiState.value.filteredNotes.map { it.noteId })
        vm.setPinnedOnly(false)

        vm.setKindFilter(NoteItemKind.NOTE)
        assertEquals(listOf("note-a", "note-b"), vm.uiState.value.filteredNotes.map { it.noteId })
        vm.setKindFilter(NoteItemKind.ARTIFACT)
        assertEquals(listOf("art-a"), vm.uiState.value.filteredNotes.map { it.noteId })
        vm.setKindFilter(null)

        vm.toggleTagFilter("ios")
        vm.toggleTagFilter("network")
        assertEquals(listOf("note-b"), vm.uiState.value.filteredNotes.map { it.noteId })

        vm.clearFilters()
        vm.setQuery("quiesce")
        assertEquals(listOf("art-a"), vm.uiState.value.filteredNotes.map { it.noteId })
    }

    @Test
    fun testNotesDraftEditAndSaveWithExpectedVersion() = runTest(UnconfinedTestDispatcher()) {
        val clock = NotesMemoryTestClock(startMs = 5_000L)
        val seed = NoteRecord(
            noteId = "note-1", kind = NoteItemKind.NOTE, title = "Initial Title",
            body = "Initial body", tags = listOf("ios"), pinned = false,
            version = 2L, updatedAtMs = 4_000L,
        )
        val client = PreviewNotesClient(records = listOf(seed))
        val vm = NotesViewModel(client = client, nowProvider = { clock.next(step = 500L) })

        vm.load()
        vm.openNote(seed)
        assertEquals(2L, vm.uiState.value.editorState?.draft?.baseVersion)
        assertEquals(false, vm.uiState.value.editorState?.draft?.dirty)
        assertEquals(NoteEditorMode.WRITE, vm.uiState.value.editorState?.mode)

        vm.setEditorMode(NoteEditorMode.PREVIEW)
        assertEquals(NoteEditorMode.PREVIEW, vm.uiState.value.editorState?.mode)

        vm.updateDraft(title = "Updated Title", body = "# Updated\n\n- Verified")
        assertTrue(vm.addDraftTag("Parity"))
        assertEquals(true, vm.uiState.value.editorState?.draft?.dirty)
        assertEquals(listOf("ios", "parity"), vm.uiState.value.editorState?.draft?.tags)

        assertTrue(vm.saveActiveDraft())
        assertNull(vm.uiState.value.activeConflict)
        assertEquals(3L, vm.uiState.value.editorState?.draft?.baseVersion)
        assertEquals(false, vm.uiState.value.editorState?.draft?.dirty)

        val updated = vm.uiState.value.records.firstOrNull { it.noteId == "note-1" }
        assertEquals(3L, updated?.version)
        assertEquals("Updated Title", updated?.title)
        assertEquals(listOf("ios", "parity"), updated?.tags)
        assertEquals(6_000L, updated?.updatedAtMs)
    }

    @Test
    fun testNotesConflictBannerAndAllThreeResolutionStrategies() = runTest(UnconfinedTestDispatcher()) {
        val clock = NotesMemoryTestClock(startMs = 10_000L)

        // 1. KeepLocal
        run {
            val base = NoteRecord(
                noteId = "note-c1", kind = NoteItemKind.NOTE, title = "Base Title",
                body = "Base body", tags = listOf("ios"), version = 3L, updatedAtMs = 9_000L,
            )
            val client = PreviewNotesClient(records = listOf(base))
            val vm = NotesViewModel(client = client, nowProvider = { clock.next() })
            vm.load()
            vm.openNote(base)
            vm.updateDraft(title = "Local Override", body = "Local body edits")

            client.upsertRemoteNote(
                NoteRecord(
                    noteId = "note-c1", kind = NoteItemKind.NOTE, title = "Remote Title",
                    body = "Remote body edits", tags = listOf("ios", "remote"),
                    version = 4L, updatedAtMs = 9_500L,
                ),
            )

            assertFalse(vm.saveActiveDraft())
            assertEquals("note-c1", vm.uiState.value.activeConflict?.noteId)
            assertEquals(3L, vm.uiState.value.activeConflict?.baseVersion)
            assertEquals(4L, vm.uiState.value.activeConflict?.remoteVersion)
            assertEquals("Local Override", vm.uiState.value.activeConflict?.localTitle)
            assertEquals("Remote Title", vm.uiState.value.activeConflict?.remoteTitle)

            val outcome = vm.resolveConflict(NoteConflictResolution.KEEP_LOCAL)
            assertEquals(NoteConflictResolution.KEEP_LOCAL, outcome?.resolution)
            assertNull(vm.uiState.value.activeConflict)
            val finalRecord = vm.uiState.value.records.firstOrNull { it.noteId == "note-c1" }
            assertEquals(5L, finalRecord?.version)
            assertEquals("Local Override", finalRecord?.title)
            assertEquals(5L, vm.uiState.value.editorState?.draft?.baseVersion)
            assertEquals(false, vm.uiState.value.editorState?.draft?.dirty)
        }

        // 2. KeepRemote
        run {
            val base = NoteRecord(
                noteId = "note-c2", kind = NoteItemKind.NOTE, title = "V1",
                body = "Old", tags = listOf("a"), version = 1L, updatedAtMs = 1_000L,
            )
            val client = PreviewNotesClient(records = listOf(base))
            val vm = NotesViewModel(client = client, nowProvider = { clock.next() })
            vm.load()
            vm.openNote(base)
            vm.updateDraft(title = "Local Draft", body = "Discard me")

            client.upsertRemoteNote(
                NoteRecord(
                    noteId = "note-c2", kind = NoteItemKind.NOTE, title = "Authoritative Remote",
                    body = "Keep this remote body", tags = listOf("remote"),
                    version = 2L, updatedAtMs = 2_000L,
                ),
            )

            assertFalse(vm.saveActiveDraft())
            assertNotNull(vm.uiState.value.activeConflict)

            val outcome = vm.resolveConflict(NoteConflictResolution.KEEP_REMOTE)
            assertEquals(NoteConflictResolution.KEEP_REMOTE, outcome?.resolution)
            assertNull(vm.uiState.value.activeConflict)
            assertEquals("Authoritative Remote", vm.uiState.value.editorState?.draft?.title)
            assertEquals("Keep this remote body", vm.uiState.value.editorState?.draft?.body)
            assertEquals(2L, vm.uiState.value.editorState?.draft?.baseVersion)
            assertEquals(false, vm.uiState.value.editorState?.draft?.dirty)
        }

        // 3. SaveAsCopy
        run {
            val base = NoteRecord(
                noteId = "note-c3", kind = NoteItemKind.ARTIFACT, title = "Release Spec",
                body = "V1 spec", tags = listOf("spec"), version = 1L, updatedAtMs = 1_000L,
            )
            val client = PreviewNotesClient(records = listOf(base))
            val vm = NotesViewModel(client = client, nowProvider = { clock.next() })
            vm.load()
            vm.openNote(base)
            vm.updateDraft(title = "Release Spec", body = "My divergent draft")

            client.upsertRemoteNote(
                NoteRecord(
                    noteId = "note-c3", kind = NoteItemKind.ARTIFACT, title = "Release Spec (Host)",
                    body = "Host updated spec", tags = listOf("spec"),
                    version = 2L, updatedAtMs = 2_000L,
                ),
            )

            assertFalse(vm.saveActiveDraft())
            assertNotNull(vm.uiState.value.activeConflict)

            val outcome = vm.resolveConflict(NoteConflictResolution.SAVE_AS_COPY)
            assertEquals(NoteConflictResolution.SAVE_AS_COPY, outcome?.resolution)
            assertEquals("Release Spec (Copy)", outcome?.copyTitle)
            assertNotNull(outcome?.createdCopy)
            assertNull(vm.uiState.value.activeConflict)
            assertEquals(2, vm.uiState.value.records.size)
            assertEquals("Release Spec (Host)", vm.uiState.value.records.firstOrNull { it.noteId == "note-c3" }?.title)
            assertEquals("Release Spec (Copy)", vm.uiState.value.editorState?.draft?.title)
            assertEquals("My divergent draft", vm.uiState.value.editorState?.draft?.body)
        }
    }

    @Test
    fun testNotesValidationErrorsAndOfflineHandling() = runTest(UnconfinedTestDispatcher()) {
        val clock = NotesMemoryTestClock()
        val client = PreviewNotesClient(records = emptyList(), isOffline = true)
        val vm = NotesViewModel(client = client, nowProvider = { clock.next() })

        vm.load()
        assertTrue(vm.uiState.value.loadState is NotesLoadState.Offline)

        client.setOffline(false)
        vm.load()
        assertEquals(NotesLoadState.Loaded, vm.uiState.value.loadState)

        vm.openNewNote(kind = NoteItemKind.NOTE)
        vm.updateDraft(title = "   ", body = "Body without title")
        assertFalse(vm.saveActiveDraft())
        assertEquals(NotesDomainError.EmptyTitle.errorDescription, vm.uiState.value.editorState?.validationError)

        assertFalse(vm.addDraftTag("bad tag"))
        assertNotNull(vm.uiState.value.editorState?.validationError)

        try {
            client.createNote(NoteItemKind.NOTE, "a".repeat(MAX_NOTE_TITLE_CHARS + 1), "ok", emptyList(), clock.next())
            fail("Expected TitleTooLong error")
        } catch (error: NotesDomainError) {
            assertEquals(NotesDomainError.TitleTooLong(MAX_NOTE_TITLE_CHARS + 1, MAX_NOTE_TITLE_CHARS), error)
        }

        try {
            client.createNote(NoteItemKind.NOTE, "Valid title", "x".repeat(MAX_NOTE_BODY_BYTES + 1), emptyList(), clock.next())
            fail("Expected ContentTooLarge error")
        } catch (error: NotesDomainError) {
            assertEquals(NotesDomainError.ContentTooLarge(MAX_NOTE_BODY_BYTES + 1, MAX_NOTE_BODY_BYTES), error)
        }

        try {
            client.resolveConflict("nonexistent", NoteConflictResolution.KEEP_REMOTE, "T", "B", emptyList(), clock.next())
            fail("Expected ConflictNotActive error")
        } catch (error: NotesDomainError) {
            assertEquals(NotesDomainError.ConflictNotActive("nonexistent"), error)
        }
    }

    // MARK: - Memory Domain Tests

    @Test
    fun testMemoryBucketTabsScopeKindAndQuerySearch() = runTest(UnconfinedTestDispatcher()) {
        val clock = NotesMemoryTestClock()
        val client = PreviewMemoryClient(entries = MemoryEntry.previewCatalog)
        val vm = MemoryViewModel(client = client, nowProvider = { clock.next() })

        vm.load()
        assertEquals(MemoryLoadState.Loaded, vm.uiState.value.loadState)
        assertEquals(listOf("bot-main", "bot-review"), vm.uiState.value.knownBotIds)

        assertEquals(MemoryBucketTab.SHARED, vm.uiState.value.selectedBucketTab)
        assertEquals(listOf("mem-shared-01", "mem-shared-02"), vm.uiState.value.filteredEntries.map { it.entryId })

        vm.setScope(MemoryScope.WORKSPACE)
        assertEquals(listOf("mem-shared-01"), vm.uiState.value.filteredEntries.map { it.entryId })
        vm.setKindFilter(MemoryEntryKind.PREFERENCE)
        assertEquals(emptyList<MemoryEntry>(), vm.uiState.value.filteredEntries)
        vm.clearFilters()

        vm.selectBucketTab(MemoryBucketTab.BOT)
        assertEquals(listOf("mem-bot-01", "mem-bot-02"), vm.uiState.value.filteredEntries.map { it.entryId })

        vm.selectBot("bot-main")
        assertEquals(listOf("mem-bot-01"), vm.uiState.value.filteredEntries.map { it.entryId })

        vm.selectBot(null)
        vm.setQuery("parity")
        assertEquals(listOf("mem-bot-02"), vm.uiState.value.filteredEntries.map { it.entryId })
    }

    @Test
    fun testMemoryHonestIncompleteBannerNeverClaimsAbsenceOnEmptyResults() = runTest(UnconfinedTestDispatcher()) {
        val clock = NotesMemoryTestClock()
        val client = PreviewMemoryClient(
            entries = emptyList(),
            incomplete = true,
            incompleteReason = "Remote index timed out after 2500ms.",
        )
        val vm = MemoryViewModel(client = client, nowProvider = { clock.next() })

        vm.load()
        assertEquals(MemoryLoadState.Loaded, vm.uiState.value.loadState)
        assertTrue(vm.uiState.value.filteredEntries.isEmpty())
        assertTrue(vm.uiState.value.isIncompleteScan)
        assertTrue(vm.uiState.value.incompleteScanMessage.contains("Remote index timed out"))
        assertTrue(vm.uiState.value.incompleteScanMessage.contains("do not prove absence"))

        assertEquals("Memory scan incomplete", vm.uiState.value.emptyStateTitle)
        assertFalse(vm.uiState.value.emptyStateTitle.lowercase().contains("no memory"))

        client.setIncompleteScan(incomplete = false, reason = null)
        vm.load()
        assertFalse(vm.uiState.value.isIncompleteScan)
        assertEquals("No memories in this bucket", vm.uiState.value.emptyStateTitle)
    }

    @Test
    fun testMemoryReadOnlyGuardEditDeleteQueueUndoToastAndFlush() = runTest(UnconfinedTestDispatcher()) {
        val clock = NotesMemoryTestClock(startMs = 20_000L)
        val client = PreviewMemoryClient(entries = MemoryEntry.previewCatalog)
        val vm = MemoryViewModel(client = client, nowProvider = { clock.next(step = 100L) })

        vm.load()
        val readOnlyEntry = vm.uiState.value.entries.first { it.readOnly }
        val writableShared = vm.uiState.value.entries.first { !it.readOnly && it.bucket.isShared }
        val writableBot = vm.uiState.value.entries.first { it.entryId == "mem-bot-01" }

        vm.beginEdit(readOnlyEntry)
        assertNull(vm.uiState.value.activeEditDraft)
        assertEquals(
            MemoryDomainError.ReadOnlyEntry(readOnlyEntry.entryId).errorDescription,
            vm.uiState.value.actionErrorMessage,
        )

        assertNull(vm.queueDelete(readOnlyEntry))
        assertTrue(vm.uiState.value.pendingMutations.isEmpty())

        val queuedDelete = vm.queueDelete(writableShared, reason = "Outdated")
        assertNotNull(queuedDelete)
        assertEquals(1, vm.uiState.value.pendingQueueCount)
        assertEquals(queuedDelete?.mutationId, vm.uiState.value.undoToast?.mutationId)
        assertEquals(true, vm.uiState.value.undoToast?.isDelete)

        assertTrue(vm.undoLastMutation())
        assertEquals(0, vm.uiState.value.pendingQueueCount)
        assertNull(vm.uiState.value.undoToast)
        assertEquals(MemoryMutationStatus.Cancelled, client.mutation(queuedDelete!!.mutationId)?.status)

        vm.beginEdit(writableShared)
        assertNotNull(vm.uiState.value.activeEditDraft)
        vm.updateEditDraft(
            title = "Prefer structured status reports",
            content = "Always report file paths and verification results.",
            tagsText = "workflow, Quality",
        )
        assertTrue(vm.submitActiveEdit())
        assertNull(vm.uiState.value.activeEditDraft)

        assertNotNull(vm.queueDelete(writableBot, reason = "Replaced host"))
        assertEquals(2, vm.uiState.value.pendingQueueCount)

        assertEquals(2, vm.flushPendingMutations())
        assertEquals(0, vm.uiState.value.pendingQueueCount)
        assertNull(vm.uiState.value.undoToast)

        val edited = vm.uiState.value.entries.firstOrNull { it.entryId == writableShared.entryId }
        assertEquals("Prefer structured status reports", edited?.title)
        assertEquals(listOf("quality", "workflow"), edited?.tags)
        assertNotEquals(writableShared.revision, edited?.revision)
        assertNull(vm.uiState.value.entries.firstOrNull { it.entryId == writableBot.entryId })
    }

    @Test
    fun testMemoryRevisionConflictAndOfflineHandling() = runTest(UnconfinedTestDispatcher()) {
        val clock = NotesMemoryTestClock(startMs = 30_000L)
        val entry = MemoryEntry(
            entryId = "mem-conflict-1", bucket = MemoryBucket.Shared, scope = MemoryScope.WORKSPACE,
            kind = MemoryEntryKind.FACT, title = "Original Fact", content = "Revision 1 content",
            tags = listOf("sync"), revision = "rev-001", updatedAtMs = 25_000L, readOnly = false,
        )
        val client = PreviewMemoryClient(entries = listOf(entry))
        val vm = MemoryViewModel(client = client, nowProvider = { clock.next() })
        vm.load()

        try {
            client.queueEdit(entry.entryId, "rev-001", "Too Large", "y".repeat(MAX_MEMORY_CONTENT_BYTES + 1), emptyList(), clock.next())
            fail("Expected ContentTooLarge error")
        } catch (error: MemoryDomainError) {
            assertEquals(MemoryDomainError.ContentTooLarge(MAX_MEMORY_CONTENT_BYTES + 1, MAX_MEMORY_CONTENT_BYTES), error)
        }

        assertNotNull(vm.queueEdit(entry.entryId, "rev-001", "Local Edit", "Local updated content", listOf("sync")))

        client.upsertRemoteEntry(
            MemoryEntry(
                entryId = entry.entryId, bucket = MemoryBucket.Shared, scope = MemoryScope.WORKSPACE,
                kind = MemoryEntryKind.FACT, title = "Remote Fact", content = "Remote revision 2 content",
                tags = listOf("sync"), revision = "rev-002", updatedAtMs = 29_000L, readOnly = false,
            ),
        )

        assertEquals(0, vm.flushPendingMutations())
        assertEquals(1, vm.uiState.value.conflictedMutations.size)
        assertEquals(MemoryMutationStatus.Conflict("rev-002"), vm.uiState.value.conflictedMutations.first().status)
        assertNotNull(vm.uiState.value.actionErrorMessage)

        client.setOffline(true)
        vm.load()
        assertTrue(vm.uiState.value.loadState is MemoryLoadState.Offline)
        assertEquals(128, MAX_MUTATION_QUEUE)
    }

    @Test
    fun testNotesAndMemoryPropagateCancellationException() = runTest(UnconfinedTestDispatcher()) {
        val cancellingNotesClient = object : NotesClient by PreviewNotesClient() {
            override suspend fun loadCatalog(): List<si.goat.mobile.features.notes.NoteRecord> {
                throw CancellationException("scope cancelled")
            }
        }
        val notesVm = NotesViewModel(client = cancellingNotesClient)
        var notesCancelled = false
        try {
            notesVm.load()
        } catch (_: CancellationException) {
            notesCancelled = true
        }
        assertTrue("NotesViewModel.load must rethrow CancellationException", notesCancelled)
        assertFalse(notesVm.uiState.value.loadState is si.goat.mobile.features.notes.NotesLoadState.Failed)

        val baseMemory = PreviewMemoryClient()
        var commitAttempts = 0
        val cancellingMemoryClient = object : MemoryClient by baseMemory {
            override suspend fun commitMutation(mutationId: String, nowMs: Long): si.goat.mobile.features.memory.MemorySnapshot {
                commitAttempts += 1
                throw CancellationException("flush cancelled")
            }
        }
        val memoryVm = MemoryViewModel(client = cancellingMemoryClient, nowProvider = { 40_000L })
        memoryVm.load()
        val editable = memoryVm.uiState.value.entries.filter { !it.readOnly }.take(2)
        assertEquals(2, editable.size)
        for (entry in editable) {
            assertNotNull(memoryVm.queueDelete(entry, reason = "test"))
        }
        var memoryCancelled = false
        try {
            memoryVm.flushPendingMutations()
        } catch (_: CancellationException) {
            memoryCancelled = true
        }
        assertTrue("MemoryViewModel.flushPendingMutations must rethrow CancellationException", memoryCancelled)
        assertEquals("Flush loop must abort immediately on cancellation", 1, commitAttempts)
        assertFalse(memoryVm.uiState.value.isFlushingQueue)
    }
}
