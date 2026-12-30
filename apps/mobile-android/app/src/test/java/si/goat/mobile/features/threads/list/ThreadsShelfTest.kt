package si.goat.mobile.features.threads.list

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.features.threads.ThreadListItemMetadata

/** Which threads stand on the Threads shelf, by desktop's rule (placeRoot in sidebarPartitionCache.ts). */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class ThreadsShelfTest {
    private class Row(val thread: ThreadSummary, val metadata: ThreadListItemMetadata)

    private fun row(id: String, rests: Boolean = true) = Row(
        ThreadSummary(id = id, title = id, projectName = "", environmentName = "", updatedRelativeLabel = "", environmentId = "m", updatedEpochMs = 1L, restsWhenIdle = rests),
        ThreadListItemMetadata(id, "m"),
    )

    private fun list(vararg rows: Row, isOpen: Boolean = false) = buildThreadListV2Partition(
        ThreadListV2Input(
            threads = rows.map { it.thread }, metadataByThreadId = rows.associate { it.thread.id to it.metadata }, nowEpochMs = 100L, settledShelfExpanded = isOpen,
        ),
    )

    private val ThreadListV2PartitionResult.rows get() = entries.filterIsInstance<ThreadListV2Entry.ThreadRow>()
    private val ThreadListV2PartitionResult.above get() =
        entries.takeWhile { it !is ThreadListV2Entry.ShelfHeader }.filterIsInstance<ThreadListV2Entry.ThreadRow>().map { it.thread.id }

    @Test
    fun aRowOnTheShelfCanAlwaysBeReopenedAlsoWhenItWasNeverSettled() {
        val row = list(row("t"), isOpen = true).rows.single()
        assertFalse("the card keeps its own word", row.isSettled)
        val actions = ThreadRowActionContext(row, ThreadListItemMetadata("t", "m"), ALL_CALLS)
        assertEquals(ThreadRowAction.Unsettle, ThreadRowActionResolver.resolveSwipe(actions).primary?.action)
        assertTrue(ThreadRowActionResolver.resolveMenu(actions).any { it.action == ThreadRowAction.Unsettle })
        assertEquals("reopened, it is kept active", listOf("t"), list(row("t", rests = false)).above)
    }

    private companion object { val ALL_CALLS = si.goat.mobile.features.threads.ThreadListActionCall.entries.toSet() }
}
