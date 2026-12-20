package si.goat.mobile.features.notes

import androidx.compose.runtime.saveable.Saver
import androidx.compose.runtime.saveable.SaverScope
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.core.NoteModelSelection
import si.goat.mobile.core.NoteOutboxRow
import si.goat.mobile.core.NoteOutboxState
import si.goat.mobile.core.NoteStartWorkRequest
import si.goat.mobile.core.NoteStatus
import si.goat.mobile.core.NoteWorkTarget

class NoteSaveableStateTest {

    private val strictBundleScope = SaverScope { value -> isBundlePrimitiveOrList(value) }

    private fun isBundlePrimitiveOrList(value: Any?): Boolean = when (value) {
        null, is String, is Int, is Boolean, is Long -> true
        is List<*> -> value.all(::isBundlePrimitiveOrList)
        else -> false
    }

    private fun <T : Any> roundTrip(saver: Saver<T, Any>, original: T): T {
        val saved = with(saver) { strictBundleScope.save(original) }
        assertNotNull("Saver must produce a non-null Bundle-safe payload", saved)
        assertTrue("Saved payload must contain only Bundle-safe primitives/lists", isBundlePrimitiveOrList(saved))
        val restored = saver.restore(saved!!)
        assertNotNull("Saver must restore the saved payload", restored)
        return restored!!
    }

    @Test
    fun noteEditorSavedStateSaverRoundTripsDirtyExistingNote() {
        val rev = "a".repeat(64)
        val original = NoteEditorSavedState(
            body = "# Release checklist\n\n- [x] Verify rotation state",
            selectionStart = 20,
            selectionEnd = 36,
            status = NoteStatus.DONE,
            editing = true,
            dirty = true,
            hasSnapshot = true,
            baseRevision = rev,
            createSessionMarker = null,
            showSourceInToolbar = false,
            noteTitle = "Release checklist",
            savedSnapshotBody = "# Release checklist\n\n- [ ] Verify rotation state",
            savedSnapshotStatus = NoteStatus.DOING,
        )

        val restored = roundTrip(NoteEditorSavedStateSaver, original)

        assertEquals(original, restored)
        assertFalse(restored.isCreate)
        assertEquals(
            NoteSavedSnapshot("# Release checklist\n\n- [ ] Verify rotation state", NoteStatus.DOING),
            restored.savedSnapshot,
        )
    }

    @Test
    fun noteEditorSavedStateSaverRoundTripsUnsavedNewNote() {
        val marker = NotesCreateSession.markCreating("env-1", "ideas/new-note.md")
        val initial = NoteEditorSavedState.initial("env-1", "ideas/new-note.md", row = null)
        assertTrue(initial.isCreate)
        assertTrue(initial.editing)
        assertTrue(initial.hasSnapshot)
        assertFalse(initial.dirty)
        assertNull(initial.baseRevision)
        assertEquals(marker, initial.createSessionMarker)

        val edited = initial
            .withBody("# Brand new note\n\nUnsaved edits", selectionStart = 16, selectionEnd = 16, markDirty = true)
            .copy(status = NoteStatus.DOING)

        val restored = roundTrip(NoteEditorSavedStateSaver, edited)

        assertEquals(edited, restored)
        assertTrue(restored.isCreate)
        assertEquals(marker, restored.createSessionMarker)
        assertTrue(restored.editing)
        assertTrue(restored.dirty)
        assertTrue(restored.hasSnapshot)
        assertNull(restored.baseRevision)
        assertEquals(NoteStatus.DOING, restored.status)
        assertEquals("# Brand new note\n\nUnsaved edits", restored.body)
    }

    @Test
    fun noteEditorSavedStateSaverClampsCorruptSelectionAndHandlesUnknownStatus() {
        val malformed = listOf<Any?>(
            "short",
            999,
            -5,
            "unknown-status",
            true,
            true,
            true,
            null,
            "create-9",
            true,
            null,
            null,
            "also-unknown",
        )
        val restored = NoteEditorSavedStateSaver.restore(malformed)
        assertNotNull(restored)
        assertEquals(5, restored!!.selectionStart)
        assertEquals(0, restored.selectionEnd)
        assertEquals(NoteStatus.IDEA, restored.status)
        assertNull(restored.savedSnapshotStatus)
        assertTrue(restored.isCreate)
    }

    @Test
    fun createSessionMarkerConsumptionIsIdempotentAcrossRecreation() {
        val marker = NotesCreateSession.markCreating("env-1", "ideas/idempotent.md")

        val first = NotesCreateSession.consumeCreatingMarker("env-1", "ideas/idempotent.md")
        assertEquals(marker, first)

        // Activity recreation passes back the restored marker and stays idempotent.
        val recreated1 = NotesCreateSession.consumeCreatingMarker("env-1", "ideas/idempotent.md", restoredMarker = first)
        val recreated2 = NotesCreateSession.consumeCreatingMarker("env-1", "ideas/idempotent.md", restoredMarker = recreated1)
        assertEquals(marker, recreated1)
        assertEquals(marker, recreated2)

        // A subsequent fresh open without a restored marker does not re-enter create mode.
        assertNull(NotesCreateSession.consumeCreatingMarker("env-1", "ideas/idempotent.md"))
    }

    @Test
    fun noteEditorSavedStateInitialAdoptsExistingOutboxRowWhenNotCreating() {
        val rev = "b".repeat(64)
        val row = NoteOutboxRow(
            environmentId = "env-1",
            path = "android/offline-draft.md",
            body = "# Offline draft",
            status = NoteStatus.DOING,
            baseRevision = rev,
            localUpdatedAt = 42L,
            state = NoteOutboxState.PENDING,
        )

        val state = NoteEditorSavedState.initial("env-1", "android/offline-draft.md", row)
        assertFalse(state.isCreate)
        assertFalse(state.editing)
        assertFalse(state.dirty)
        assertTrue(state.hasSnapshot)
        assertEquals("# Offline draft", state.body)
        assertEquals(NoteStatus.DOING, state.status)
        assertEquals(rev, state.baseRevision)
    }

    @Test
    fun noteStartWorkSavedStateSaverRoundTripsHostSelectionAndFrozenAttempt() {
        val target = NoteWorkTarget.Host(host = "cc-03", projectPath = "/home/ubuntu/goat-pen")
        val model = NoteModelSelection(instanceId = "openai", model = "gpt-6.3-astra")
        val attempt = NoteWorkAttempt(
            requestId = "req-abc",
            input = NoteStartWorkRequest(
                path = "android/release-checklist.md",
                requestId = "req-abc",
                target = target,
                modelSelection = model,
            ),
            ambiguous = true,
        )
        val original = NoteStartWorkSavedState(
            selectedHost = "cc-03",
            selectedTarget = target,
            selectedModel = model,
            attempt = attempt,
            error = "The launch outcome is unknown.",
        )

        val restored = roundTrip(NoteStartWorkSavedStateSaver, original)
        assertEquals(original, restored)
    }

    @Test
    fun noteStartWorkSavedStateSaverRoundTripsHubSelectionBeforeLaunch() {
        val original = NoteStartWorkSavedState(
            selectedHost = null,
            selectedTarget = NoteWorkTarget.Hub("proj-docs"),
            selectedModel = null,
            attempt = beginNoteWorkAttempt("req-fresh"),
            error = null,
        )

        val restored = roundTrip(NoteStartWorkSavedStateSaver, original)
        assertEquals(original, restored)
    }

    @Test
    fun notesIndexSavedStateSaverRoundTripsChosenHubDraftPathAndValidationError() {
        val original = NotesIndexSavedState(
            selectedEnvironmentId = "host-cc03-ts",
            draftEnvironmentId = "host-cc03-ts",
            draftPath = "sprint/plan.md",
            validationError = "Use note.md or folder/note.md without hidden or empty path segments.",
        )

        val restored = roundTrip(NotesIndexSavedStateSaver, original)
        assertEquals(original, restored)
    }
}
