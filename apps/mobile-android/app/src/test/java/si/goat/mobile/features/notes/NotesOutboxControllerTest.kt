package si.goat.mobile.features.notes

import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.core.NoteDocumentItem
import si.goat.mobile.core.NoteOutboxRow
import si.goat.mobile.core.NoteOutboxState
import si.goat.mobile.core.NoteStatus
import si.goat.mobile.core.NoteWriteOutcome
import si.goat.mobile.core.NoteWriteRequest

class NotesOutboxControllerTest {

    private class MemoryOutboxStorage(initial: List<NoteOutboxRow> = emptyList()) : NotesOutboxStorage {
        val map = initial.associateBy { it.environmentId to it.path }.toMutableMap()
        override suspend fun load(): List<NoteOutboxRow> = map.values.toList()
        override suspend fun save(row: NoteOutboxRow) {
            map[row.environmentId to row.path] = row
        }
        override suspend fun remove(row: NoteOutboxRow) {
            map.remove(row.environmentId to row.path)
        }
    }

    private fun doc(path: String, body: String, rev: String, status: NoteStatus = NoteStatus.IDEA) =
        NoteDocumentItem(
            path = path,
            folder = path.substringBefore("/", "").takeIf { path.contains("/") },
            title = path,
            status = status,
            revision = rev,
            updatedAt = "2026-12-19T00:00:00Z",
            body = body,
        )

    @Test
    fun enqueueFlushAcknowledgeAndRebaseContinuingSession() = runTest {
        val rev1 = "1".repeat(64)
        val rev2 = "2".repeat(64)
        val rev3 = "3".repeat(64)
        val storage = MemoryOutboxStorage()
        val controller = NotesOutboxController(storage)

        val base1 = controller.enqueue(
            NoteEdit("env-1", "roadmap.md", "v1", NoteStatus.IDEA, rev1, 10L),
        )
        assertEquals(rev1, base1)
        assertEquals(1, controller.getSnapshot().size)

        val sentInputs = mutableListOf<NoteWriteRequest>()
        controller.flush(
            environmentId = "env-1",
            send = { req ->
                sentInputs.add(req)
                NoteDelivery.Saved(doc(req.path, req.body, rev2, req.status ?: NoteStatus.IDEA))
            },
            canSend = { true },
        )
        assertTrue(controller.getSnapshot().isEmpty())
        assertEquals(rev1, sentInputs.single().baseRevision)

        // Continuing the same edit session rebases on rev2 automatically.
        val base2 = controller.enqueue(
            edit = NoteEdit("env-1", "roadmap.md", "v2", NoteStatus.DOING, rev1, 20L),
            continues = NoteSavedSnapshot(body = "v1", status = NoteStatus.IDEA),
        )
        assertEquals(rev2, base2)

        controller.flush(
            environmentId = "env-1",
            send = { req ->
                sentInputs.add(req)
                NoteDelivery.Saved(doc(req.path, req.body, rev3, req.status ?: NoteStatus.DOING))
            },
            canSend = { true },
        )
        assertEquals(rev2, sentInputs.last().baseRevision)
        assertTrue(controller.getSnapshot().isEmpty())
    }

    @Test
    fun conflictAndResolveMineOrTheirs() = runTest {
        val rev1 = "1".repeat(64)
        val revHub = "9".repeat(64)
        val hubDoc = doc("roadmap.md", "hub version", revHub, NoteStatus.DOING)
        val storage = MemoryOutboxStorage()
        val controller = NotesOutboxController(storage)

        controller.enqueue(NoteEdit("env-1", "roadmap.md", "phone version", NoteStatus.DONE, rev1, 10L))
        controller.flush(
            environmentId = "env-1",
            send = { NoteDelivery.Conflict(hubDoc) },
            canSend = { true },
        )

        val conflictRow = controller.getSnapshot().single()
        assertEquals(NoteOutboxState.CONFLICT, conflictRow.state)
        assertEquals(hubDoc, conflictRow.current)

        // Keep mine rebases onto hub revision and becomes pending again.
        controller.resolve("env-1", "roadmap.md", NoteConflictChoice.MINE)
        val rebased = controller.getSnapshot().single()
        assertEquals(NoteOutboxState.PENDING, rebased.state)
        assertEquals(revHub, rebased.baseRevision)
        assertNull(rebased.current)

        // Conflict again then resolve theirs removes draft completely.
        controller.flush("env-1", { NoteDelivery.Conflict(hubDoc) }, { true })
        controller.resolve("env-1", "roadmap.md", NoteConflictChoice.THEIRS)
        assertTrue(controller.getSnapshot().isEmpty())
    }

    @Test
    fun discardChecksVersionAndInFlightGuard() = runTest {
        val storage = MemoryOutboxStorage()
        val controller = NotesOutboxController(storage)
        controller.enqueue(NoteEdit("env-1", "a.md", "hello", NoteStatus.IDEA, null, 50L))

        assertFalse(controller.discard("env-1", "a.md", version = 49L))
        assertEquals(1, controller.getSnapshot().size)
        assertTrue(controller.discard("env-1", "a.md", version = 50L))
        assertTrue(controller.getSnapshot().isEmpty())
    }

    @Test
    fun deliverNoteWriteHandlesExistsRaceByReadingHubDoc() = runTest {
        val hubDoc = doc("new.md", "already on hub", "a".repeat(64))
        val delivery = deliverNoteWrite(
            input = NoteWriteRequest("new.md", "my draft", NoteStatus.IDEA, baseRevision = null),
            write = { Result.success(NoteWriteOutcome.Exists) },
            read = { Result.success(hubDoc) },
        )
        assertEquals(NoteDelivery.Conflict(hubDoc), delivery)
    }

    @Test
    fun acknowledgePreservesNewerEditArrivingWhileInFlight() {
        val rev1 = "1".repeat(64)
        val rev2 = "2".repeat(64)
        val baseRow = NoteOutboxRow("env-1", "a.md", "v1", NoteStatus.IDEA, rev1, 10L)
        val inFlight = markNoteInFlight(baseRow)
        val newer = enqueueNote(listOf(inFlight), NoteEdit("env-1", "a.md", "v2", NoteStatus.IDEA, rev1, 20L)).single()

        val afterAck = acknowledgeNote(newer, sentVersion = 10L, revision = rev2)
        assertNotNull(afterAck)
        assertEquals("v2", afterAck!!.body)
        assertEquals(rev2, afterAck.baseRevision)
        assertNull(afterAck.inFlight)
    }
}
