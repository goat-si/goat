package si.goat.mobile.ui.features.threads

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.features.threads.PendingThreadDraft
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.features.threads.ThreadMoveDirection
import si.goat.mobile.features.threads.ThreadsListActionsClient
import si.goat.mobile.features.threads.list.ThreadHostAccessSnapshot
import si.goat.mobile.features.threads.list.ThreadListV2Entry
import si.goat.mobile.features.threads.list.ThreadListV2Input
import si.goat.mobile.features.threads.list.ThreadListV2PartitionResult
import si.goat.mobile.features.threads.list.ThreadRowAction
import si.goat.mobile.features.threads.list.ThreadsRowActionsController
import si.goat.mobile.features.threads.list.buildThreadListV2Partition
import si.goat.mobile.features.threads.list.pinnedRowMove
import si.goat.mobile.features.threads.list.planPinnedRowMove
import si.goat.mobile.preview.PreviewGoatCoreClient

/** Moving a pinned thread from the row menu writes a full order or nothing. */
class ThreadsListPinnedTopTest {

    private fun thread(id: String, pinned: Boolean = false, envId: String = "host-1", updated: Long = 1_000L) = ThreadSummary(
        id = id,
        title = "Thread $id",
        projectName = "goat",
        environmentName = "Mac Studio",
        updatedRelativeLabel = "5m",
        environmentId = envId,
        isPinned = pinned,
        updatedEpochMs = updated,
    )

    private fun meta(id: String, envId: String = "host-1") = ThreadListItemMetadata(id, envId)

    private fun partition(
        threads: List<ThreadSummary>,
        meta: Map<String, ThreadListItemMetadata> = emptyMap(),
        drafts: List<PendingThreadDraft> = emptyList(),
        snoozedExpanded: Boolean = false,
        settledExpanded: Boolean = false,
        selectedMachineId: String? = null,
        searchQuery: String = "",
    ): ThreadListV2PartitionResult = buildThreadListV2Partition(
        ThreadListV2Input(
            threads = threads,
            metadataByThreadId = meta,
            pendingDrafts = drafts,
            selectedMachineId = selectedMachineId,
            searchQuery = searchQuery,
            nowEpochMs = NOW,
            snoozedShelfExpanded = snoozedExpanded,
            settledShelfExpanded = settledExpanded,
        ),
    )

    private fun ThreadListV2PartitionResult.keys() = entries.map { it.key }

    private fun moveFixture(): Pair<List<ThreadSummary>, Map<String, ThreadListItemMetadata>> {
        val threads = listOf(
            thread("a", pinned = true),
            thread("b", pinned = true, envId = "host-2"),
            thread("c", pinned = true),
            thread("hidden-snoozed", pinned = true),
        )
        val meta = mapOf(
            "a" to meta("a").copy(pinOrderKey = "b"),
            "b" to meta("b", envId = "host-2").copy(pinOrderKey = "d", status = ThreadListStatus.APPROVAL),
            "c" to meta("c").copy(pinOrderKey = "f"),
            "hidden-snoozed" to meta("hidden-snoozed").copy(pinOrderKey = "c", snoozedUntilEpochMs = NOW + 60_000L),
        )
        return threads to meta
    }

    @Test
    fun movingAmongUnkeyedPinsGivesEveryShownPinAKeyInTheNewOrder() {
        val threads = listOf(thread("k", pinned = true), thread("u-new", pinned = true), thread("u-old", pinned = true))
        val meta = mapOf(
            "k" to meta("k").copy(pinOrderKey = "m"),
            "u-new" to meta("u-new").copy(createdAtEpochMs = 900L),
            "u-old" to meta("u-old").copy(createdAtEpochMs = 100L),
        )
        val move = pinnedRowMove(partition(threads, meta).entries, threads, meta, ThreadHostAccessSnapshot())
        assertEquals(listOf("k", "u-new", "u-old"), move.shown.map { it.id })
        val writes = planPinnedRowMove("u-old", up = true, move = move)!!.toMap()
        val keys = move.keysById + writes
        assertEquals(listOf("k", "u-old", "u-new"), move.shown.map { it.id }.sortedBy { keys[it] })
    }

    @Test
    fun aPinTheMoveCannotRewriteIsNotMovable() {
        val (threads, meta) = moveFixture()
        val readOnly = meta + ("b" to meta.getValue("b").copy(pinReorderSupported = false))
        val move = pinnedRowMove(partition(threads, readOnly).entries, threads, readOnly, ThreadHostAccessSnapshot())
        assertEquals(setOf("a", "c"), move.movableIds)
    }

    @Test
    fun theRowMenuMoveWritesThePlannedKeyInsteadOfTheMachineLocalMove() = runTest(UnconfinedTestDispatcher()) {
        val (threads, meta) = moveFixture()
        val entries = partition(threads, meta).entries
        val move = pinnedRowMove(entries, threads, meta, ThreadHostAccessSnapshot())
        val preview = PreviewGoatCoreClient()
        val written = mutableListOf<Pair<String, String?>>()
        var machineLocalMoves = 0
        val client = object : ThreadsListActionsClient by preview {
            override suspend fun pinThread(threadId: String, restoreOrderKey: String?): CoreActionResult {
                written += threadId to restoreOrderKey
                return CoreActionResult.Accepted
            }
            override suspend fun moveThread(threadId: String, direction: ThreadMoveDirection): CoreActionResult {
                machineLocalMoves++
                return CoreActionResult.Accepted
            }
        }
        val controller = ThreadsRowActionsController(client, backgroundScope) { NOW }
        val rowC = entries.filterIsInstance<ThreadListV2Entry.ThreadRow>().single { it.thread.id == "c" }
        controller.performAction(ThreadRowAction.MoveUp, rowC, meta["c"], pinnedMove = move)
        assertEquals(planPinnedRowMove("c", up = true, move = move), written.map { (id, key) -> id to key!! })
        assertEquals(0, machineLocalMoves)
        assertNull(controller.state.value.alert)

        val readOnly = move.copy(movableIds = setOf("a", "c"))
        val rowA = entries.filterIsInstance<ThreadListV2Entry.ThreadRow>().single { it.thread.id == "a" }
        written.clear()
        val unkeyedNeighbour = readOnly.copy(keysById = readOnly.keysById + ("b" to null))
        controller.performAction(ThreadRowAction.MoveDown, rowA, meta["a"], pinnedMove = unkeyedNeighbour)
        assertTrue("Rewriting b's key is refused before anything is sent", written.isEmpty())
        assertNotNull(controller.state.value.alert)
    }

    private companion object {
        const val NOW = 10_000L
        const val PRIORITY_HEADER = "v2-priority-header"
    }
}
