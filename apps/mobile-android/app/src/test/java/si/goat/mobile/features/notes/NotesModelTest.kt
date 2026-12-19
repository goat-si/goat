package si.goat.mobile.features.notes

import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.A8TestStringResolver
import si.goat.mobile.core.CoreValueResult
import si.goat.mobile.core.NoteDeleteOutcome
import si.goat.mobile.core.NoteModelSelection
import si.goat.mobile.core.NoteOutboxRow
import si.goat.mobile.core.NoteOutboxState
import si.goat.mobile.core.NoteSentEdit
import si.goat.mobile.core.NoteStartWorkOutcome
import si.goat.mobile.core.NoteStartWorkRequest
import si.goat.mobile.core.NoteStatus
import si.goat.mobile.core.NoteSummaryItem
import si.goat.mobile.core.NoteThreadLink
import si.goat.mobile.core.NoteThreadResult
import si.goat.mobile.core.NoteWorkTarget
import si.goat.mobile.core.NoteWriteOutcome
import si.goat.mobile.core.NoteWriteRequest
import si.goat.mobile.core.PreviewNotesHostCalls

private fun NotesText.resolveEnglish(): String = when (this) {
    is NotesText.Res -> {
        if (args.isEmpty()) {
            A8TestStringResolver.getString(id)
        } else {
            val resolvedArgs = Array<Any>(args.size) { i ->
                when (val arg = args[i]) {
                    is NotesText -> arg.resolveEnglish()
                    else -> arg
                }
            }
            A8TestStringResolver.getString(id, *resolvedArgs)
        }
    }
    is NotesText.Raw -> text
    is NotesText.Joined -> parts.joinToString(separator) { it.resolveEnglish() }
}

class NotesModelTest {

    @Test
    fun validateNotePathEnforcesContractsRules() {
        assertEquals("ideas.md", validateNotePath("  ideas.md  "))
        assertEquals("android/release.md", validateNotePath("android/release.md"))
        // Decomposed Korean/accented string normalizes to NFC.
        val decomposed = "cafe\u0301/note.md"
        assertEquals("caf\u00e9/note.md", validateNotePath(decomposed))

        assertNull(validateNotePath(""))
        assertNull(validateNotePath(".md"))
        assertNull(validateNotePath("note.txt"))
        assertNull(validateNotePath(".hidden/note.md"))
        assertNull(validateNotePath("folder/.hidden.md"))
        assertNull(validateNotePath("a/b/c.md"))
        assertNull(validateNotePath("folder//note.md"))
        assertNull(validateNotePath("folder\\note.md"))
        assertNull(validateNotePath("folder:x/note.md"))
        assertNull(validateNotePath(" folder/note.md".replace(" folder", "folder ")))
    }

    @Test
    fun noteListRowsMergesOutboxAndSortsPinnedThenFoldersThenUpdatedAt() {
        val server = listOf(
            NoteSummaryItem(
                path = "zeta.md",
                folder = null,
                title = "Zeta",
                status = NoteStatus.IDEA,
                pinned = false,
                preview = "root older",
                revision = "a".repeat(64),
                updatedAt = "2026-12-18T10:00:00Z",
            ),
            NoteSummaryItem(
                path = "alpha/plan.md",
                folder = "alpha",
                title = "Alpha plan",
                status = NoteStatus.DOING,
                pinned = false,
                preview = "alpha",
                revision = "b".repeat(64),
                updatedAt = "2026-12-18T12:00:00Z",
            ),
            NoteSummaryItem(
                path = "ops/pin.md",
                folder = "ops",
                title = "Pinned ops",
                status = NoteStatus.DONE,
                pinned = true,
                preview = "pinned",
                revision = "c".repeat(64),
                updatedAt = "2026-12-18T08:00:00Z",
            ),
        )
        val outbox = listOf(
            NoteOutboxRow(
                environmentId = "env-1",
                path = "alpha/new-draft.md",
                body = "# Draft heading\n\nBody text",
                status = NoteStatus.DOING,
                baseRevision = null,
                localUpdatedAt = 100L,
                state = NoteOutboxState.PENDING,
            ),
            NoteOutboxRow(
                environmentId = "env-1",
                path = "zeta.md",
                body = "No heading body",
                status = NoteStatus.DONE,
                baseRevision = "a".repeat(64),
                localUpdatedAt = 101L,
                state = NoteOutboxState.CONFLICT,
            ),
            NoteOutboxRow(
                environmentId = "other-env",
                path = "ignored.md",
                body = "# Ignored",
                status = NoteStatus.IDEA,
                baseRevision = null,
                localUpdatedAt = 102L,
            ),
        )

        val rows = noteListRows("env-1", server, outbox)
        assertEquals(4, rows.size)
        // Pinned first, then root folder ("") -> "Notes", then "alpha" (newest updatedAt first).
        assertEquals("ops/pin.md", rows[0].path)
        assertEquals("Pinned", rows[0].group.resolveEnglish())
        assertEquals("zeta.md", rows[1].path)
        assertEquals("Notes", rows[1].group.resolveEnglish())
        assertEquals("Zeta", rows[1].title)
        assertEquals(NoteSyncState.CONFLICT, rows[1].sync)
        assertEquals("alpha/plan.md", rows[2].path)
        assertEquals("alpha", rows[2].group.resolveEnglish())
        assertEquals("alpha/new-draft.md", rows[3].path)
        assertEquals("Draft heading", rows[3].title)
        assertEquals(NoteSyncState.PENDING, rows[3].sync)
    }

    @Test
    fun syncStateAndLabelsMatchRnCopy() {
        assertEquals(NoteSyncState.SYNCED, noteSyncState(null))
        assertNull(noteSyncLabel(NoteSyncState.SYNCED))

        val pending = NoteOutboxRow("e", "a.md", "x", NoteStatus.IDEA, null, 1L, NoteOutboxState.PENDING)
        assertEquals(NoteSyncState.PENDING, noteSyncState(pending))
        assertEquals("Saved on this phone · syncs when connected", noteSyncLabel(NoteSyncState.PENDING)?.resolveEnglish())

        val syncing = pending.copy(inFlight = NoteSentEdit("x", NoteStatus.IDEA, null, 1L))
        assertEquals(NoteSyncState.SYNCING, noteSyncState(syncing))
        assertEquals("Syncing…", noteSyncLabel(NoteSyncState.SYNCING)?.resolveEnglish())

        val conflict = pending.copy(state = NoteOutboxState.CONFLICT)
        assertEquals(NoteSyncState.CONFLICT, noteSyncState(conflict))
        assertEquals("Needs your choice", noteSyncLabel(NoteSyncState.CONFLICT)?.resolveEnglish())
    }

    @Test
    fun diffNoteLinesComputesLineLcsAndHandlesLargeBlockCap() {
        val diff = diffNoteLines("a\nb\nc", "a\nx\nc")
        assertFalse(diff.wholeBlock)
        assertEquals(
            listOf(
                NoteDiffLine("a", NoteDiffLineKind.UNCHANGED),
                NoteDiffLine("b", NoteDiffLineKind.ADDED),
                NoteDiffLine("c", NoteDiffLineKind.UNCHANGED),
            ),
            diff.phone,
        )
        assertEquals(
            listOf(
                NoteDiffLine("a", NoteDiffLineKind.UNCHANGED),
                NoteDiffLine("x", NoteDiffLineKind.REMOVED),
                NoteDiffLine("c", NoteDiffLineKind.UNCHANGED),
            ),
            diff.hub,
        )

        val largePhone = "x".repeat(70_000)
        val largeHub = "y".repeat(70_000)
        val largeDiff = diffNoteLines(largePhone, largeHub)
        assertTrue(largeDiff.wholeBlock)
        assertEquals(NoteDiffLineKind.ADDED, largeDiff.phone.single().kind)
        assertEquals(NoteDiffLineKind.REMOVED, largeDiff.hub.single().kind)
    }

    @Test
    fun noteEditorSupportDetectsLineBreakModes() {
        assertEquals(NoteEditorSupport.Live("\n"), noteEditorSupport("a\nb"))
        assertEquals(NoteEditorSupport.Live("\r\n"), noteEditorSupport("a\r\nb"))
        assertTrue(noteEditorSupport("a\rb") is NoteEditorSupport.Source)
        assertTrue(noteEditorSupport("a\r\nb\nc") is NoteEditorSupport.Source)
    }

    @Test
    fun workAttemptFreezesFirstCapturedPayload() {
        val start = beginNoteWorkAttempt("req-1")
        val firstTarget = NoteWorkTarget.Hub("proj-1")
        val secondTarget = NoteWorkTarget.Host("cc-03", "/home/ubuntu/goat")
        val captured = captureNoteWorkAttempt(start, "roadmap.md", firstTarget, NoteModelSelection("openai", "gpt-6.3"))
        assertNotNull(captured.input)
        assertEquals("req-1", captured.input!!.requestId)
        assertEquals(firstTarget, captured.input!!.target)

        val secondCapture = captureNoteWorkAttempt(captured, "other.md", secondTarget, null)
        assertEquals(captured, secondCapture)
    }

    @Test
    fun draftAccessAndThreadPresentationAndAttachmentHelpersMatchRn() {
        assertTrue(canEditNoteDraft(allowed = true, connected = true, knownEnvironment = true))
        assertTrue(canEditNoteDraft(allowed = false, connected = false, knownEnvironment = true))
        assertFalse(canEditNoteDraft(allowed = false, connected = true, knownEnvironment = true))
        assertFalse(canEditNoteDraft(allowed = false, connected = false, knownEnvironment = false))

        val noResult = noteThreadPresentation(NoteThreadLink("t1", host = null, lastResult = null), null)
        assertEquals("Thread · This hub", noResult.label.resolveEnglish())
        assertEquals("No result yet", noResult.status.resolveEnglish())

        val running = noteThreadPresentation(
            NoteThreadLink("t2", host = "cc-03", lastResult = NoteThreadResult("running", null, null)),
            "Build check",
        )
        assertEquals("Build check · cc-03", running.label.resolveEnglish())
        assertEquals("Running · No result reported", running.status.resolveEnglish())

        val done = noteThreadPresentation(
            NoteThreadLink("t3", host = null, lastResult = NoteThreadResult("completed", "succeeded", "All green")),
            "Release",
        )
        assertEquals("Completed · Completed", done.status.resolveEnglish())

        assertEquals("▶ demo.mp4", playableMediaLabel("https://example.com/demo.mp4?x=1", ""))
        assertEquals("▶ Clip", playableMediaLabel("/.attachments/0123456789abcdef.mp3", "Clip"))
        assertNull(playableMediaLabel("/.attachments/0123456789abcdef.png", "Shot"))

        assertEquals(
            ".attachments/0123456789abcdef.png",
            resolveNoteFilePath("android/note.md", "/.attachments/0123456789abcdef.png"),
        )
        assertEquals(
            ".attachments/0123456789abcdef.png",
            resolveNoteFilePath("android/note.md", "../.attachments/0123456789abcdef.png"),
        )
        assertNull(resolveNoteFilePath("android/note.md", "https://example.com/a.png"))
        assertNull(resolveNoteFilePath("android/note.md", "../../etc/passwd"))
    }

    @Test
    fun createSessionAndAttemptStoreAndPreviewHostCallsBehaveDeterministically() = runTest {
        NotesCreateSession.markCreating("env-1", "scratch.md")
        assertTrue(NotesCreateSession.consumeCreating("env-1", "scratch.md"))
        assertFalse(NotesCreateSession.consumeCreating("env-1", "scratch.md"))

        val host = PreviewNotesHostCalls()
        val feed = (host.loadNotesFeed(PreviewNotesHostCalls.ENV_MAC_LAN) as CoreValueResult.Success).value
        assertEquals(3, feed.notes.size)
        val emptyFeed = (host.loadNotesFeed(PreviewNotesHostCalls.ENV_CC03_TS) as CoreValueResult.Success).value
        assertTrue(emptyFeed.notes.isEmpty())

        // Create new note, write update, detect stale conflict, start work idempotently, delete.
        val created = (host.writeNote(
            PreviewNotesHostCalls.ENV_MAC_LAN,
            NoteWriteRequest("scratch.md", "# Scratch\n\nBody", NoteStatus.IDEA, baseRevision = null),
        ) as CoreValueResult.Success).value as NoteWriteOutcome.Saved
        assertEquals("Scratch", created.note.title)

        val duplicateCreate = (host.writeNote(
            PreviewNotesHostCalls.ENV_MAC_LAN,
            NoteWriteRequest("scratch.md", "Another", NoteStatus.IDEA, baseRevision = null),
        ) as CoreValueResult.Success).value
        assertTrue(duplicateCreate is NoteWriteOutcome.Exists)

        val workReq = NoteStartWorkRequest(
            path = "scratch.md",
            requestId = "req-fixed",
            target = NoteWorkTarget.Hub("proj-goat"),
        )
        val started1 = (host.startNoteWork(PreviewNotesHostCalls.ENV_MAC_LAN, workReq) as CoreValueResult.Success)
            .value as NoteStartWorkOutcome.Started
        val started2 = (host.startNoteWork(PreviewNotesHostCalls.ENV_MAC_LAN, workReq) as CoreValueResult.Success)
            .value as NoteStartWorkOutcome.Started
        assertEquals(started1.threadId, started2.threadId)

        val staleDelete = (host.deleteNote(
            PreviewNotesHostCalls.ENV_MAC_LAN,
            "scratch.md",
            baseRevision = created.note.revision,
        ) as CoreValueResult.Success).value
        assertTrue(staleDelete is NoteDeleteOutcome.Conflict)

        val deleted = (host.deleteNote(
            PreviewNotesHostCalls.ENV_MAC_LAN,
            "scratch.md",
            baseRevision = started1.note.revision,
        ) as CoreValueResult.Success).value
        assertTrue(deleted is NoteDeleteOutcome.Deleted)
    }
}
