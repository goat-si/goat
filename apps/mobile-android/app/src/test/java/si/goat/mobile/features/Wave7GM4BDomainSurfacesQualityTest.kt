package si.goat.mobile.features

import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.ViewModelStore
import androidx.lifecycle.ViewModelStoreOwner
import java.io.File
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.async
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNotSame
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test
import si.goat.mobile.features.gitwrite.GitCommitDraft
import si.goat.mobile.features.gitwrite.GitFileStatus
import si.goat.mobile.features.gitwrite.GitRepoSnapshot
import si.goat.mobile.features.gitwrite.GitWorkingFile
import si.goat.mobile.features.gitwrite.GitWorktreeSummary
import si.goat.mobile.features.gitwrite.GitWriteClient
import si.goat.mobile.features.gitwrite.GitWriteDomainError
import si.goat.mobile.features.gitwrite.GitWriteViewModel
import si.goat.mobile.features.gitwrite.M4BRoute
import si.goat.mobile.features.gitwrite.PreviewGitWriteClient
import si.goat.mobile.features.mediastudio.MediaDeleteConfirmationState
import si.goat.mobile.features.mediastudio.MediaGalleryFilter
import si.goat.mobile.features.mediastudio.MediaStudioClient
import si.goat.mobile.features.mediastudio.MediaStudioSnapshot
import si.goat.mobile.features.mediastudio.MediaStudioViewModel
import si.goat.mobile.features.mediastudio.PreviewMediaStudioClient
import si.goat.mobile.features.memory.MemoryDomainError
import si.goat.mobile.features.memory.MemoryEntry
import si.goat.mobile.features.memory.MemoryLoadState
import si.goat.mobile.features.memory.MemoryViewModel
import si.goat.mobile.features.memory.PreviewMemoryClient
import si.goat.mobile.features.notes.NoteConflictResolution
import si.goat.mobile.features.notes.NoteItemKind
import si.goat.mobile.features.notes.NoteRecord
import si.goat.mobile.features.notes.NotesClient
import si.goat.mobile.features.notes.NotesDomainError
import si.goat.mobile.features.notes.NotesLoadState
import si.goat.mobile.features.notes.NotesMarkdownBlock
import si.goat.mobile.features.notes.NotesMarkdownInline
import si.goat.mobile.features.notes.NotesMarkdownParser
import si.goat.mobile.features.notes.NotesViewModel
import si.goat.mobile.features.notes.PreviewNotesClient

@OptIn(ExperimentalCoroutinesApi::class)
class Wave7GM4BDomainSurfacesQualityTest {

    // 1. Lifecycle ViewModels (All 4 M4-B Surfaces)

    @Test
    fun allFourM4BViewModelsExtendAndroidXViewModel() {
        assertTrue(
            "GitWriteViewModel must extend androidx.lifecycle.ViewModel",
            ViewModel::class.java.isAssignableFrom(GitWriteViewModel::class.java),
        )
        assertTrue(
            "NotesViewModel must extend androidx.lifecycle.ViewModel",
            ViewModel::class.java.isAssignableFrom(NotesViewModel::class.java),
        )
        assertTrue(
            "MemoryViewModel must extend androidx.lifecycle.ViewModel",
            ViewModel::class.java.isAssignableFrom(MemoryViewModel::class.java),
        )
        assertTrue(
            "MediaStudioViewModel must extend androidx.lifecycle.ViewModel",
            ViewModel::class.java.isAssignableFrom(MediaStudioViewModel::class.java),
        )

        // Real ViewModelStore retention across simulated rotation + client-swap isolation + clear.
        val store = ViewModelStore()
        val owner = object : ViewModelStoreOwner {
            override val viewModelStore: ViewModelStore = store
        }
        val clientA = PreviewNotesClient()
        val clientB = PreviewNotesClient()
        val keyA = "m4b_notes_${clientA::class.java.name}_${System.identityHashCode(clientA)}"
        val keyB = "m4b_notes_${clientB::class.java.name}_${System.identityHashCode(clientB)}"

        val vm1 = ViewModelProvider(owner, NotesViewModel.factory(clientA))[keyA, NotesViewModel::class.java]
        vm1.openNewNote()
        vm1.updateDraft(title = "Survives rotation")

        val vm1AfterRotation = ViewModelProvider(owner, NotesViewModel.factory(clientA))[keyA, NotesViewModel::class.java]
        assertSame("Same owner + same client must retain ViewModel instance", vm1, vm1AfterRotation)
        assertEquals("Survives rotation", vm1AfterRotation.uiState.value.editorState?.draft?.title)

        val vm2SwappedClient = ViewModelProvider(owner, NotesViewModel.factory(clientB))[keyB, NotesViewModel::class.java]
        assertNotSame("Swapping client under same owner must not reuse stale ViewModel", vm1, vm2SwappedClient)
        assertNull(vm2SwappedClient.uiState.value.editorState)

        store.clear()
        val vmAfterClear = ViewModelProvider(owner, NotesViewModel.factory(clientA))[keyA, NotesViewModel::class.java]
        assertNotSame("Cleared ViewModelStore must create a fresh ViewModel", vm1, vmAfterClear)
    }

    // 3. GitWrite Safety P0s

    @Test
    fun gitWriteLoadDetectsSwitchedRepoAndClearsStaleDraftsAndConfirmation() = runTest(UnconfinedTestDispatcher()) {
        val repoA = GitRepoSnapshot(
            environmentId = "env-1",
            repoPath = "/repos/alpha",
            currentBranch = "feat/a",
            hasMergeConflicts = false,
            files = listOf(
                GitWorkingFile("a.kt", GitFileStatus.MODIFIED, staged = false, unstaged = true, untracked = false, conflicted = false),
            ),
            branches = listOf("feat/a", "main"),
            worktrees = listOf(GitWorktreeSummary("/repos/alpha", "feat/a", "1111111", true)),
        )
        val repoB = repoA.copy(
            repoPath = "/repos/beta",
            currentBranch = "feat/b",
            files = listOf(
                GitWorkingFile("a.kt", GitFileStatus.MODIFIED, staged = false, unstaged = true, untracked = false, conflicted = false),
            ),
            worktrees = listOf(GitWorktreeSummary("/repos/beta", "feat/b", "2222222", true)),
        )
        var currentSnapshot = repoA
        val base = PreviewGitWriteClient(initialSnapshot = repoA)
        val switchingClient = object : GitWriteClient by base {
            override suspend fun loadSnapshot(): GitRepoSnapshot = currentSnapshot
        }
        val vm = GitWriteViewModel(client = switchingClient, nowProvider = { 1_700_000_000_000L })
        vm.load()

        vm.toggleStageSelection("a.kt")
        vm.updateCommitDraft(GitCommitDraft(subject = "Draft for alpha", body = "Alpha only"))
        vm.requestDiscardConfirmation(listOf("a.kt"))
        assertNotNull(vm.uiState.value.activeConfirmation)
        assertEquals(listOf("a.kt"), vm.uiState.value.activeConfirmation?.affectedPaths)
        assertEquals("feat/a", vm.uiState.value.activeConfirmation?.branchName)

        // Switch underlying repo and reload via load().
        currentSnapshot = repoB
        vm.load()

        assertEquals("/repos/beta", vm.uiState.value.snapshot?.repoPath)
        assertNull("Repo switch via load() must clear stale confirmation", vm.uiState.value.activeConfirmation)
        assertTrue("Repo switch via load() must clear stale selections", vm.uiState.value.selectedStagePaths.isEmpty())
        assertEquals("Repo switch via load() must reset commit draft", GitCommitDraft(), vm.uiState.value.commitDraft)
    }

    @Test
    fun gitWriteConfirmationGuardsAgainstDoubleSubmitStaleTokenAndSurfacesSheetErrors() = runTest(UnconfinedTestDispatcher()) {
        val discardCalls = AtomicInteger(0)
        val gate = CompletableDeferred<Unit>()
        val base = PreviewGitWriteClient()
        val guardedClient = object : GitWriteClient by base {
            override suspend fun discardChanges(
                paths: List<String>,
                confirmationToken: String?,
                nowMs: Long,
            ): GitRepoSnapshot {
                discardCalls.incrementAndGet()
                gate.await()
                return base.discardChanges(paths, confirmationToken, nowMs)
            }
        }
        val vm = GitWriteViewModel(client = guardedClient, nowProvider = { 1_700_000_000_000L })
        vm.load()

        val unstagedPath = vm.uiState.value.unstagedFiles.first().path
        vm.requestDiscardConfirmation(listOf(unstagedPath))
        val challenge = vm.uiState.value.activeConfirmation!!.challenge

        // Stale token rejected without calling client.
        vm.confirmPendingChallenge(expectedToken = "gitc_wrong_token", requireArmed = true)
        assertEquals(0, discardCalls.get())
        assertEquals(GitWriteDomainError.InvalidConfirmationToken, vm.uiState.value.lastError)

        // Unarmed confirmation rejected when requireArmed = true.
        vm.confirmPendingChallenge(expectedToken = challenge.token, requireArmed = true)
        assertEquals(0, discardCalls.get())

        // Arm and launch two concurrent confirm calls -> only ONE may execute.
        vm.setConfirmationArmed(true)
        val first = launch { vm.confirmPendingChallenge(expectedToken = challenge.token, requireArmed = true) }
        val second = launch { vm.confirmPendingChallenge(expectedToken = challenge.token, requireArmed = true) }
        gate.complete(Unit)
        first.join()
        second.join()
        assertEquals("Double-submit must execute discard at most once", 1, discardCalls.get())

        // Sheet error surfacing: invalid branch name while sheet is open populates sheetErrorMessage.
        vm.updatePickerState { it.copy(isPresented = true) }
        vm.createBranch(name = "bad branch name", checkout = true)
        assertNotNull("Sheet error must surface inside modal sheet", vm.uiState.value.pickerState.sheetErrorMessage)

        // Stash confirmation invalidates when affected files change on same repo/branch.
        val stashBase = GitRepoSnapshot(
            environmentId = "env-stash",
            repoPath = "/repos/stash",
            currentBranch = "main",
            hasMergeConflicts = false,
            files = listOf(
                GitWorkingFile("one.kt", GitFileStatus.MODIFIED, staged = false, unstaged = true, untracked = false, conflicted = false),
            ),
            branches = listOf("main"),
            worktrees = listOf(GitWorktreeSummary("/repos/stash", "main", "1111111", true)),
        )
        var liveStashSnap = stashBase
        val stashBaseClient = PreviewGitWriteClient(initialSnapshot = stashBase)
        val dynamicStashClient = object : GitWriteClient by stashBaseClient {
            override suspend fun loadSnapshot(): GitRepoSnapshot = liveStashSnap
        }
        val stashVm = GitWriteViewModel(client = dynamicStashClient, nowProvider = { 1_700_000_000_000L })
        stashVm.load()
        stashVm.requestStashConfirmation(message = "wip", includeUntracked = false)
        assertEquals(listOf("one.kt"), stashVm.uiState.value.activeConfirmation?.affectedPaths)

        // New modified file appears on same repo & branch -> refresh must invalidate stale stash challenge.
        liveStashSnap = stashBase.copy(
            files = stashBase.files + GitWorkingFile("two.kt", GitFileStatus.MODIFIED, staged = false, unstaged = true, untracked = false, conflicted = false),
        )
        stashVm.load()
        assertNull("Changed stash affected file set must invalidate prior confirmation", stashVm.uiState.value.activeConfirmation)

        // Fail closed without loaded snapshot (Offline).
        val offlineClient = PreviewGitWriteClient(initialSnapshot = stashBase)
        val offlineVm = GitWriteViewModel(client = offlineClient, nowProvider = { 1_700_000_000_000L })
        offlineVm.load()
        offlineVm.requestStashConfirmation(message = "wip", includeUntracked = false)
        offlineVm.setConfirmationArmed(true)
        val tokenBeforeOffline = offlineVm.uiState.value.activeConfirmation!!.challenge.token
        offlineClient.setOffline(true)
        offlineVm.load() // Transitions loadState to Offline (snapshot == null).
        offlineVm.confirmPendingChallenge(expectedToken = tokenBeforeOffline)
        assertEquals(GitWriteDomainError.InvalidConfirmationToken, offlineVm.uiState.value.lastError)
        assertNull(offlineVm.uiState.value.activeConfirmation)
    }

    // 4. Notes Safety & Markdown P0s

    @Test
    fun notesDeleteConfirmationAndUnsavedDraftExitGuard() = runTest(UnconfinedTestDispatcher()) {
        val deleteCalls = AtomicInteger(0)
        val base = PreviewNotesClient()
        val recordingClient = object : NotesClient by base {
            override suspend fun deleteNote(noteId: String) {
                deleteCalls.incrementAndGet()
                base.deleteNote(noteId)
            }

            override suspend fun deleteNote(noteId: String, expectedVersion: Long) {
                deleteCalls.incrementAndGet()
                base.deleteNote(noteId, expectedVersion)
            }
        }
        val vm = NotesViewModel(client = recordingClient, nowProvider = { 1_766_200_000_000L })
        vm.load()
        val note = vm.uiState.value.records.first()
        vm.openNote(note)

        // Delete confirmation does NOT delete until confirmed.
        vm.requestDeleteConfirmation(note.noteId)
        assertEquals(note.noteId, vm.uiState.value.pendingDeleteNote?.noteId)
        assertEquals(0, deleteCalls.get())
        vm.cancelDeleteConfirmation()
        assertNull(vm.uiState.value.pendingDeleteNote)
        assertEquals(0, deleteCalls.get())

        // Unsaved draft exit guard blocks close AND blocks delete when dirty.
        vm.updateDraft(title = "Modified unsaved title")
        assertTrue(vm.uiState.value.editorState?.draft?.dirty == true)
        vm.requestDeleteConfirmation(note.noteId)
        assertNull("Dirty draft must block delete confirmation until saved or discarded", vm.uiState.value.pendingDeleteNote)
        assertNotNull(vm.uiState.value.editorState?.validationError)

        vm.requestCloseEditor()
        assertNotNull("Dirty editor must stay open behind discard guard", vm.uiState.value.editorState)
        assertTrue("Discard confirmation dialog must show", vm.uiState.value.showDiscardDraftDialog)

        vm.dismissDiscardDraftDialog()
        assertFalse(vm.uiState.value.showDiscardDraftDialog)
        assertNotNull(vm.uiState.value.editorState)

        vm.requestCloseEditor()
        vm.confirmDiscardAndCloseEditor()
        assertNull(vm.uiState.value.editorState)
        assertFalse(vm.uiState.value.showDiscardDraftDialog)

        // Clean draft closes immediately without confirmation dialog.
        vm.openNote(note)
        vm.requestCloseEditor()
        assertNull(vm.uiState.value.editorState)
        assertFalse(vm.uiState.value.showDiscardDraftDialog)

        // Revision-bound delete: if newer remote revision arrives while confirmation is open, delete is rejected.
        vm.requestDeleteConfirmation(note.noteId)
        assertEquals(note.version, vm.uiState.value.pendingDeleteNote?.version)
        vm.receiveRemoteNote(note.copy(title = "Newer Remote Revision", version = note.version + 1L))
        assertFalse("Delete confirmation must reject stale revision", vm.confirmDeleteNote())
        assertEquals(0, deleteCalls.get())

        // Older remote revision (regression) must be rejected monotonically.
        vm.receiveRemoteNote(note.copy(title = "Stale Regressed Revision", version = note.version))
        assertEquals(
            "Older remote version must never overwrite newer stored note",
            "Newer Remote Revision",
            vm.uiState.value.records.first { it.noteId == note.noteId }.title,
        )

        // Refresh inside ViewModel keeps Loaded state and resets isRefreshing.
        vm.refresh()
        assertEquals(NotesLoadState.Loaded, vm.uiState.value.loadState)
        assertFalse(vm.uiState.value.isRefreshing)

        // Confirmed delete on matching current revision removes note.
        vm.requestDeleteConfirmation(note.noteId)
        assertTrue(vm.confirmDeleteNote())
        assertEquals(1, deleteCalls.get())
        assertNull(vm.uiState.value.pendingDeleteNote)

        // Edits while saveActiveDraft is in flight are blocked so they cannot be silently discarded.
        val saveGate = CompletableDeferred<Unit>()
        val slowSaveBase = PreviewNotesClient()
        val slowSaveClient = object : NotesClient by slowSaveBase {
            override suspend fun saveNote(
                noteId: String,
                expectedVersion: Long,
                title: String,
                body: String,
                tags: List<String>,
                nowMs: Long,
            ): NoteRecord {
                saveGate.await()
                return slowSaveBase.saveNote(noteId, expectedVersion, title, body, tags, nowMs)
            }
        }
        val saveVm = NotesViewModel(client = slowSaveClient, nowProvider = { 1_766_205_000_000L })
        saveVm.load()
        val editTarget = saveVm.uiState.value.records.first()
        saveVm.openNote(editTarget)
        saveVm.updateDraft(title = "Committed Title")
        val saveJob = async { saveVm.saveActiveDraft() }
        assertTrue(saveVm.uiState.value.editorState?.isSaving == true)
        saveVm.updateDraft(title = "Mid-save mutation should be ignored")
        assertEquals("Committed Title", saveVm.uiState.value.editorState?.draft?.title)
        saveGate.complete(Unit)
        assertTrue(saveJob.await())
        assertEquals("Committed Title", saveVm.uiState.value.editorState?.draft?.title)

        // Default NotesClient.deleteNote(noteId, expectedVersion) fails closed with RevisionConflict on mismatch.
        val defaultCheckBase = PreviewNotesClient()
        val minimalClient = object : NotesClient {
            override suspend fun loadCatalog() = defaultCheckBase.loadCatalog()
            override suspend fun createNote(kind: NoteItemKind, title: String, body: String, tags: List<String>, nowMs: Long) =
                defaultCheckBase.createNote(kind, title, body, tags, nowMs)
            override suspend fun saveNote(noteId: String, expectedVersion: Long, title: String, body: String, tags: List<String>, nowMs: Long) =
                defaultCheckBase.saveNote(noteId, expectedVersion, title, body, tags, nowMs)
            override suspend fun upsertRemoteNote(record: NoteRecord) = defaultCheckBase.upsertRemoteNote(record)
            override suspend fun resolveConflict(noteId: String, strategy: NoteConflictResolution, localTitle: String, localBody: String, localTags: List<String>, nowMs: Long) =
                defaultCheckBase.resolveConflict(noteId, strategy, localTitle, localBody, localTags, nowMs)
            override suspend fun deleteNote(noteId: String) = defaultCheckBase.deleteNote(noteId)
        }
        val firstNote = minimalClient.loadCatalog().first()
        try {
            minimalClient.deleteNote(firstNote.noteId, expectedVersion = firstNote.version - 1L)
            fail("Default revision-checked deleteNote must reject stale expectedVersion")
        } catch (err: NotesDomainError) {
            assertTrue(err is NotesDomainError.RevisionConflict)
        }

        // In-flight delete locks the affected editor so intervening edits cannot be accepted and discarded.
        val deleteGate = CompletableDeferred<Unit>()
        val slowDelBase = PreviewNotesClient()
        val slowDelClient = object : NotesClient by slowDelBase {
            override suspend fun deleteNote(noteId: String, expectedVersion: Long) {
                deleteGate.await()
                slowDelBase.deleteNote(noteId, expectedVersion)
            }
        }
        val delVm = NotesViewModel(client = slowDelClient, nowProvider = { 1_766_206_000_000L })
        delVm.load()
        val delTarget = delVm.uiState.value.records.first()
        delVm.openNote(delTarget)
        delVm.requestDeleteConfirmation(delTarget.noteId)
        val delJob = async { delVm.confirmDeleteNote() }
        assertEquals(delTarget.noteId, delVm.uiState.value.deletingNoteId)
        delVm.updateDraft(title = "Must be blocked while deleting")
        assertEquals(delTarget.title, delVm.uiState.value.editorState?.draft?.title)
        deleteGate.complete(Unit)
        assertTrue(delJob.await())
        assertNull(delVm.uiState.value.deletingNoteId)
    }

    @Test
    fun notesReceiveRemoteNoteNeverCallsSaveNoteAndStillResolvesConflict() = runTest(UnconfinedTestDispatcher()) {
        val saveCalls = AtomicInteger(0)
        val base = PreviewNotesClient()
        val recordingClient = object : NotesClient by base {
            override suspend fun saveNote(
                noteId: String,
                expectedVersion: Long,
                title: String,
                body: String,
                tags: List<String>,
                nowMs: Long,
            ): NoteRecord {
                saveCalls.incrementAndGet()
                return base.saveNote(noteId, expectedVersion, title, body, tags, nowMs)
            }
        }
        val vm = NotesViewModel(client = recordingClient, nowProvider = { 1_766_210_000_000L })
        vm.load()
        val seed = vm.uiState.value.records.first()
        vm.openNote(seed)
        vm.updateDraft(title = "Local dirty edit", body = "Divergent draft")

        val remoteUpdate = seed.copy(
            title = "Remote concurrent edit",
            body = "Host version",
            version = seed.version + 1L,
            updatedAtMs = seed.updatedAtMs + 5_000L,
        )
        vm.receiveRemoteNote(remoteUpdate)

        assertEquals("receiveRemoteNote must NEVER call saveNote()", 0, saveCalls.get())
        assertNotNull("Conflict must be flagged", vm.uiState.value.activeConflict)
        assertEquals(remoteUpdate.version, vm.uiState.value.activeConflict?.remoteVersion)

        // Resolution still works cleanly without prior saveNote hack.
        val outcome = vm.resolveConflict(NoteConflictResolution.KEEP_REMOTE)
        assertNotNull(outcome)
        assertNull(vm.uiState.value.activeConflict)
        assertEquals("Remote concurrent edit", vm.uiState.value.editorState?.draft?.title)
    }

    @Test
    fun notesMarkdownParserHandlesHeadingsListsTasksCodeQuotesAndInlineFormatting() {
        val markdown = """
            # Heading One
            ## Heading Two
            #NotAHeading should stay paragraph with ~single tilde~ and ~~struck~~
            - [x] Done task with **bold** and *italic*
            - [ ] Open task with `inline()` and [Docs](https://goat.si)
            1. Ordered item
            > Quoted callout line
            ---
            ```kotlin
            val x = 1
            ```
        """.trimIndent()

        val blocks = NotesMarkdownParser.parse(markdown)
        assertTrue(blocks[0] is NotesMarkdownBlock.Heading && (blocks[0] as NotesMarkdownBlock.Heading).level == 1)
        assertTrue(blocks[1] is NotesMarkdownBlock.Heading && (blocks[1] as NotesMarkdownBlock.Heading).level == 2)

        val paragraph = blocks[2] as NotesMarkdownBlock.Paragraph
        assertTrue(
            "Single tilde must stay literal (DESIGN.md §9)",
            paragraph.inlines.any { it is NotesMarkdownInline.Plain && it.text.contains("~single tilde~") },
        )
        assertTrue(
            "Double tilde must parse as Strikethrough",
            paragraph.inlines.any { it is NotesMarkdownInline.Strikethrough && it.text == "struck" },
        )

        val doneTask = blocks[3] as NotesMarkdownBlock.TaskItem
        assertTrue(doneTask.checked)
        assertTrue(doneTask.inlines.any { it is NotesMarkdownInline.Bold && it.text == "bold" })
        assertTrue(doneTask.inlines.any { it is NotesMarkdownInline.Italic && it.text == "italic" })

        val openTask = blocks[4] as NotesMarkdownBlock.TaskItem
        assertFalse(openTask.checked)
        assertTrue(openTask.inlines.any { it is NotesMarkdownInline.InlineCode && it.code == "inline()" })
        assertTrue(openTask.inlines.any { it is NotesMarkdownInline.Link && it.label == "Docs" && it.url == "https://goat.si" })

        assertTrue(blocks[5] is NotesMarkdownBlock.OrderedItem && (blocks[5] as NotesMarkdownBlock.OrderedItem).number == 1)
        assertTrue(blocks[6] is NotesMarkdownBlock.BlockQuote)
        assertTrue(blocks[7] is NotesMarkdownBlock.HorizontalRule)
        val code = blocks[8] as NotesMarkdownBlock.CodeBlock
        assertEquals("kotlin", code.language)
        assertEquals("val x = 1", code.code)

        // Fidelity edge cases: `# C#`, `_italic_` vs `snake_case`, and 4-backtick fences with embedded triple backticks.
        val fidelity = """
            # C#
            Use _underscore italic_ and keep snake_case_var literal.
            ````markdown
            ```kotlin
            val nested = true
            ```
            ````
        """.trimIndent()
        val fidelityBlocks = NotesMarkdownParser.parse(fidelity)
        val csharpHeading = fidelityBlocks[0] as NotesMarkdownBlock.Heading
        assertEquals(listOf(NotesMarkdownInline.Plain("C#")), csharpHeading.inlines)
        val italicPara = fidelityBlocks[1] as NotesMarkdownBlock.Paragraph
        assertTrue(italicPara.inlines.any { it is NotesMarkdownInline.Italic && it.text == "underscore italic" })
        assertTrue(italicPara.inlines.any { it is NotesMarkdownInline.Plain && it.text.contains("snake_case_var") })
        val nestedCode = fidelityBlocks[2] as NotesMarkdownBlock.CodeBlock
        assertEquals("markdown", nestedCode.language)
        assertTrue(nestedCode.code.contains("```kotlin"))

        // Ordered task item & link with balanced parentheses in URL.
        val extraBlocks = NotesMarkdownParser.parse("1. [x] Ordered task with [fn](https://example.com/path(1))")
        val orderedTask = extraBlocks[0] as NotesMarkdownBlock.TaskItem
        assertTrue(orderedTask.checked)
        assertTrue(orderedTask.inlines.any { it is NotesMarkdownInline.Link && it.url == "https://example.com/path(1)" })
    }

    // 5. Memory Safety & Design P0s

    @Test
    fun memoryConfirmationsDuplicateMutationGuardAndCleanIcon() = runTest(UnconfinedTestDispatcher()) {
        assertNotEquals("Psychology", M4BRoute.MEMORY.androidIconToken)
        assertNotEquals("brain.head.profile", M4BRoute.MEMORY.sfSymbol)

        val client = PreviewMemoryClient(entries = MemoryEntry.previewCatalog)
        val vm = MemoryViewModel(client = client, nowProvider = { 1_766_300_000_000L })
        vm.load()
        val writable = vm.uiState.value.entries.first { !it.readOnly }

        // Delete confirmation holds entry without queueing until confirmed.
        vm.requestDeleteConfirmation(writable)
        assertEquals(writable.entryId, vm.uiState.value.pendingDeleteEntry?.entryId)
        assertEquals(0, vm.uiState.value.pendingQueueCount)

        assertNotNull(vm.confirmQueueDelete())
        assertNull(vm.uiState.value.pendingDeleteEntry)
        assertEquals(1, vm.uiState.value.pendingQueueCount)

        // Duplicate pending mutation on the same entryId MUST be rejected by BOTH ViewModel and PreviewMemoryClient.
        val duplicateEdit = vm.queueEdit(
            entryId = writable.entryId,
            expectedRevision = writable.revision,
            title = "Conflicting second edit",
            content = "Should be blocked while delete is pending",
            tags = emptyList(),
        )
        assertNull("Duplicate pending mutation for same entry must be rejected", duplicateEdit)
        assertEquals(1, vm.uiState.value.pendingQueueCount)
        assertNotNull(vm.uiState.value.actionErrorMessage)

        try {
            client.queueEdit(writable.entryId, writable.revision, "Direct dup", "Should throw", emptyList(), 1_766_300_001_000L)
            fail("PreviewMemoryClient must independently reject duplicate pending mutations")
        } catch (err: MemoryDomainError) {
            assertTrue(err is MemoryDomainError.InvalidMutationTransition)
        }

        // Refresh inside ViewModel keeps Loaded state and resets isRefreshing.
        vm.refresh()
        assertEquals(MemoryLoadState.Loaded, vm.uiState.value.loadState)
        assertFalse(vm.uiState.value.isRefreshing)
        assertEquals(1, vm.uiState.value.pendingQueueCount)

        // Flush confirmation holds until confirmed.
        vm.requestFlushConfirmation()
        assertTrue(vm.uiState.value.showFlushConfirmation)
        assertEquals(1, vm.uiState.value.pendingQueueCount)

        val committed = vm.confirmFlushPendingMutations()
        assertEquals(1, committed)
        assertFalse(vm.uiState.value.showFlushConfirmation)
        assertEquals(0, vm.uiState.value.pendingQueueCount)

        // Mid-submit edits in Memory edit sheet are blocked while isSubmitting == true.
        val submitGate = CompletableDeferred<Unit>()
        val slowMemBase = PreviewMemoryClient(entries = MemoryEntry.previewCatalog)
        val slowMemClient = object : si.goat.mobile.features.memory.MemoryClient by slowMemBase {
            override suspend fun queueEdit(
                entryId: String,
                expectedRevision: String,
                title: String,
                content: String,
                tags: List<String>,
                nowMs: Long,
            ) = run {
                submitGate.await()
                slowMemBase.queueEdit(entryId, expectedRevision, title, content, tags, nowMs)
            }
        }
        val slowMemVm = MemoryViewModel(client = slowMemClient, nowProvider = { 1_766_305_000_000L })
        slowMemVm.load()
        val memTarget = slowMemVm.uiState.value.entries.first { !it.readOnly }
        slowMemVm.beginEdit(memTarget)
        slowMemVm.updateEditDraft(title = "Locked Title", content = "Locked Content")
        val submitJob = async { slowMemVm.submitActiveEdit() }
        assertTrue(slowMemVm.uiState.value.activeEditDraft?.isSubmitting == true)
        slowMemVm.updateEditDraft(title = "Mid-submit edit must be ignored")
        assertEquals("Locked Title", slowMemVm.uiState.value.activeEditDraft?.title)
        submitGate.complete(Unit)
        assertTrue(submitJob.await())
        assertNull(slowMemVm.uiState.value.activeEditDraft)
    }

    // 6. MediaStudio State P0s

    @Test
    fun mediaStudioDeleteConfirmationBindsAssetIdAndCancelsStaleSearchRaces() = runTest(UnconfinedTestDispatcher()) {
        val slowGate = CompletableDeferred<Unit>()
        val base = PreviewMediaStudioClient()
        val racingClient = object : MediaStudioClient by base {
            override suspend fun loadSnapshot(filter: MediaGalleryFilter): MediaStudioSnapshot {
                val snapshot = base.loadSnapshot(filter)
                if (filter.query == "slow-query") {
                    slowGate.await()
                }
                return snapshot
            }
        }
        val vm = MediaStudioViewModel(client = racingClient, nowProvider = { 1_765_040_000_000L })
        vm.load()

        val assetA = vm.uiState.value.assets[0]
        val assetB = vm.uiState.value.assets[1]

        // Request delete on A, then switch preview to B -> stale pending delete for A must clear!
        vm.openPreview(assetA)
        vm.requestDeleteConfirmation(assetA)
        assertEquals(assetA.assetId, vm.uiState.value.deleteConfirmation.pendingAsset?.assetId)

        vm.openPreview(assetB)
        assertEquals(
            "Switching preview asset must clear stale delete confirmation",
            MediaDeleteConfirmationState.None,
            vm.uiState.value.deleteConfirmation,
        )

        // Explicit assetId mismatch guard prevents deleting the wrong asset.
        vm.requestDeleteConfirmation(assetA)
        val wrongDelete = vm.confirmDeleteAsset(expectedAssetId = assetB.assetId)
        assertNull("Mismatched expectedAssetId must refuse deletion", wrongDelete)
        assertTrue("Asset A must NOT be deleted on ID mismatch", vm.uiState.value.assets.any { it.assetId == assetA.assetId })

        // Out-of-order search/filter race: slow query must NOT overwrite newer fast query.
        val slowJob = async { vm.setSearchQuery("slow-query") }
        vm.setSearchQuery("telemetry")
        assertEquals(listOf("asset-studio-02", "asset-studio-03"), vm.filteredAssets.map { it.assetId })

        slowGate.complete(Unit)
        slowJob.await()
        assertEquals("telemetry", vm.uiState.value.filter.query)
        assertEquals(
            "Superseded slow search must never overwrite newer search results",
            listOf("asset-studio-02", "asset-studio-03"),
            vm.filteredAssets.map { it.assetId },
        )

        // ViewModelScope launcher cancels prior in-flight search job immediately.
        val scopedGate = CompletableDeferred<Unit>()
        val cancellingClient = object : MediaStudioClient by PreviewMediaStudioClient() {
            override suspend fun loadSnapshot(filter: MediaGalleryFilter): MediaStudioSnapshot {
                if (filter.query == "cancel-me") scopedGate.await()
                return PreviewMediaStudioClient().loadSnapshot(filter)
            }
        }
        val scopedVm = MediaStudioViewModel(
            client = cancellingClient,
            nowProvider = { 1_765_040_000_000L },
            externalScope = this,
        )
        val firstJob = scopedVm.launchSetSearchQuery("cancel-me")
        val secondJob = scopedVm.launchSetSearchQuery("chime")
        secondJob.join()
        assertTrue("Superseded search job must be cancelled", firstJob.isCancelled)
        assertEquals(listOf("asset-studio-03"), scopedVm.filteredAssets.map { it.assetId })

        // An outstanding load started BEFORE delete commits must NOT restore the deleted asset.
        val staleLoadGate = CompletableDeferred<Unit>()
        val deleteBase = PreviewMediaStudioClient()
        val staleLoadClient = object : MediaStudioClient by deleteBase {
            var loads = 0
            override suspend fun loadSnapshot(filter: MediaGalleryFilter): MediaStudioSnapshot {
                loads += 1
                val snap = deleteBase.loadSnapshot(filter)
                if (loads == 2) staleLoadGate.await()
                return snap
            }
        }
        val deleteVm = MediaStudioViewModel(client = staleLoadClient, nowProvider = { 1_765_040_000_000L })
        deleteVm.load()
        val victim = deleteVm.uiState.value.assets.first()
        val staleRefresh = async { deleteVm.load() }
        deleteVm.requestDeleteConfirmation(victim)
        assertNotNull(deleteVm.confirmDeleteAsset(expectedAssetId = victim.assetId))
        staleLoadGate.complete(Unit)
        staleRefresh.await()
        assertFalse(
            "Stale pre-delete load must never restore deleted asset",
            deleteVm.uiState.value.assets.any { it.assetId == victim.assetId },
        )

        // Fallible previewCacheStats() after successful deleteAsset() must NOT keep deleted asset visible.
        val statsFailBase = PreviewMediaStudioClient()
        val statsFailClient = object : MediaStudioClient by statsFailBase {
            override suspend fun previewCacheStats() = throw RuntimeException("transient stats error")
        }
        val statsFailVm = MediaStudioViewModel(client = statsFailClient, nowProvider = { 1_765_045_000_000L })
        statsFailVm.load()
        val doomed = statsFailVm.uiState.value.assets.first()
        statsFailVm.requestDeleteConfirmation(doomed)
        assertNotNull(statsFailVm.confirmDeleteAsset(expectedAssetId = doomed.assetId))
        assertFalse(
            "Deleted asset must be removed locally even if cache stats fetch fails",
            statsFailVm.uiState.value.assets.any { it.assetId == doomed.assetId },
        )
    }

    // 7. Systemic Typography (>=12sp), Forbidden Icon, Inset & Gate Ratchets

    @Test
    fun ownedM4BSourcesRespectTypographyFloorInsetsForbiddenIconsAndGuards() {
        val root = findFeaturesRoot()
        val ownedFiles = listOf(
            "gitwrite/GitWriteComponents.kt",
            "gitwrite/GitWriteModels.kt",
            "gitwrite/GitWriteScreen.kt",
            "gitwrite/GitWriteState.kt",
            "gitwrite/GitWriteViewModel.kt",
            "gitwrite/M4BRouteRegistry.kt",
            "gitwrite/M4BScreenFactory.kt",
            "notes/NotesComponents.kt",
            "notes/NotesMarkdownParser.kt",
            "notes/NotesModels.kt",
            "notes/NotesScreen.kt",
            "notes/NotesState.kt",
            "notes/NotesViewModel.kt",
            "memory/MemoryComponents.kt",
            "memory/MemoryModels.kt",
            "memory/MemoryScreen.kt",
            "memory/MemoryState.kt",
            "memory/MemoryViewModel.kt",
            "mediastudio/MediaStudioModels.kt",
            "mediastudio/MediaStudioScreen.kt",
            "mediastudio/MediaStudioState.kt",
            "mediastudio/MediaStudioViewModel.kt",
        ).map { File(root, it) }

        val subFloorViolations = mutableListOf<String>()
        val forbiddenIconViolations = mutableListOf<String>()
        val subFloorRegex = Regex("""\blabelSmall\b|\b(11|10|9|8)\.sp\b|\bGoatSemanticBadge\b""")
        val forbiddenIconRegex = Regex("""\bPsychology\b|brain\.head\.profile""")

        for (file in ownedFiles) {
            assertTrue("Expected owned file ${file.path}", file.isFile)
            file.readLines().forEachIndexed { idx, line ->
                if (subFloorRegex.containsMatchIn(line)) {
                    subFloorViolations += "${file.name}:${idx + 1}: ${line.trim()}"
                }
                if (forbiddenIconRegex.containsMatchIn(line)) {
                    forbiddenIconViolations += "${file.name}:${idx + 1}: ${line.trim()}"
                }
            }
        }
        assertTrue(
            "Owned M4-B files must not use 11.sp/labelSmall/GoatSemanticBadge:\n${subFloorViolations.joinToString("\n")}",
            subFloorViolations.isEmpty(),
        )
        assertTrue(
            "Owned M4-B files must not use Psychology or brain.head.profile:\n${forbiddenIconViolations.joinToString("\n")}",
            forbiddenIconViolations.isEmpty(),
        )

        val screenFiles = listOf(
            "gitwrite/GitWriteScreen.kt",
            "notes/NotesScreen.kt",
            "memory/MemoryScreen.kt",
            "mediastudio/MediaStudioScreen.kt",
        ).map { File(root, it) }
        for (screen in screenFiles) {
            val content = screen.readText()
            assertTrue("${screen.name} must use ViewModelProvider / LocalViewModelStoreOwner", content.contains("LocalViewModelStoreOwner"))
            assertTrue("${screen.name} must apply statusBars insets", content.contains("statusBarsPadding") || content.contains("WindowInsets.statusBars"))
            assertTrue("${screen.name} must apply navigationBars insets", content.contains("navigationBarsPadding"))
            assertTrue("${screen.name} must apply imePadding", content.contains("imePadding"))
        }

        val notesScreen = File(root, "notes/NotesScreen.kt").readText()
        assertTrue("NotesScreen must wire BackHandler for unsaved draft guard", notesScreen.contains("BackHandler"))

    }

    private fun findFeaturesRoot(): File {
        val candidates = listOf(
            File("src/main/java/si/goat/mobile/features"),
            File("app/src/main/java/si/goat/mobile/features"),
            File("apps/mobile-android/app/src/main/java/si/goat/mobile/features"),
        )
        return candidates.firstOrNull { it.isDirectory }
            ?: error("Could not locate features directory from ${File(".").absolutePath}")
    }
}
