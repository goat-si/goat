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
import si.goat.mobile.features.threads.ThreadListStatus

/** Which threads stand on the Threads shelf, by desktop's rule (placeRoot in sidebarPartitionCache.ts). */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class ThreadsShelfTest {
    private class Row(val thread: ThreadSummary, val metadata: ThreadListItemMetadata)

    private fun row(id: String, rests: Boolean = true, at: Long = 1L, change: (Row) -> Row = { it }) = change(
        Row(
            ThreadSummary(id = id, title = id, projectName = "", environmentName = "", updatedRelativeLabel = "", environmentId = "m", updatedEpochMs = at, restsWhenIdle = rests),
            ThreadListItemMetadata(id, "m"),
        ),
    )

    private fun Row.meta(change: ThreadListItemMetadata.() -> ThreadListItemMetadata) = Row(thread, metadata.change())
    private fun list(vararg rows: Row, isOpen: Boolean = false, change: ThreadListV2Input.() -> ThreadListV2Input = { this }) = buildThreadListV2Partition(
        ThreadListV2Input(
            threads = rows.map { it.thread }, metadataByThreadId = rows.associate { it.thread.id to it.metadata }, nowEpochMs = 100L, settledShelfExpanded = isOpen,
        ).change(),
    )

    private val ThreadListV2PartitionResult.shelf get() = entries.filterIsInstance<ThreadListV2Entry.ShelfHeader>().singleOrNull { it.kind == ThreadListV2ShelfKind.SETTLED }
    private val ThreadListV2PartitionResult.rows get() = entries.filterIsInstance<ThreadListV2Entry.ThreadRow>()
    private val ThreadListV2PartitionResult.above get() =
        entries.takeWhile { it !is ThreadListV2Entry.ShelfHeader }.filterIsInstance<ThreadListV2Entry.ThreadRow>().map { it.thread.id }

    @Test
    fun anIdleThreadThatNobodySettledStandsOnTheShelfAndOneKeptActiveAboveIt() {
        val list = list(row("idle"), row("kept", rests = false), row("settled", rests = true) { it.meta { copy(isSettled = true) } })
        assertEquals(listOf("kept"), list.above)
        assertEquals(2, list.shelf!!.count)
        assertFalse(list.shelf!!.expanded)
    }

    @Test
    fun whatRunsNeedsYouIsUnreadPinnedOrSnoozedIsNeverOnIt() {
        // A failed thread that was read rests like any other, as on web.
        val busy = ThreadListStatus.entries.filter { it !in setOf(ThreadListStatus.READY, ThreadListStatus.LIMITED, ThreadListStatus.FAILED) }.map { status -> row(status.name) { it.meta { copy(status = status) } } }
        val list = list(
            *busy.toTypedArray(), row("unread") { it.meta { copy(hasUnseenCompletion = true) } },
            row("failed") { it.meta { copy(status = ThreadListStatus.FAILED, hasUnseenCompletion = true) } }, row("pinned") { Row(it.thread.copy(isPinned = true), it.metadata) },
            row("snoozed") { it.meta { copy(snoozedUntilEpochMs = 500L) } }, row("delegated") { it.meta { copy(isRemoteDelegatedChild = true, status = ThreadListStatus.WORKING) } },
        )
        assertEquals(null, list.shelf)
        assertEquals(busy.size + 4, list.rows.size)
    }

    @Test
    fun aThreadThatWasReadMovesToTheShelfOnlyWhenPriorityLetsItGo() {
        val unread = list(row("t") { it.meta { copy(hasUnseenCompletion = true) } })
        val held = list(row("t")) { copy(priorityHolds = unread.priorityRootKeys) }
        assertEquals(listOf("t"), held.above)
        assertEquals(null, held.shelf)
        val released = list(row("t")) { copy(priorityHolds = unread.priorityRootKeys, priorityReleases = unread.priorityRootKeys.keys) }
        assertEquals(1, released.shelf!!.count)
    }

    @Test
    fun aRowOnTheShelfCanAlwaysBeReopenedAlsoWhenItWasNeverSettled() {
        val row = list(row("t"), isOpen = true).rows.single()
        assertFalse("the card keeps its own word", row.isSettled)
        val actions = ThreadRowActionContext(row, ThreadListItemMetadata("t", "m"), ALL_CALLS)
        assertEquals(ThreadRowAction.Unsettle, ThreadRowActionResolver.resolveSwipe(actions).primary?.action)
        assertTrue(ThreadRowActionResolver.resolveMenu(actions).any { it.action == ThreadRowAction.Unsettle })
        assertEquals("reopened, it is kept active", listOf("t"), list(row("t", rests = false)).above)
    }

    @Test
    fun aMachineThatCannotSettleThreadsKeepsItsList() =
        assertEquals(listOf("t"), list(row("t") { it.meta { copy(settlementSupported = false) } }).above)

    @Test
    fun theOpenThreadKeepsItsRowOnAClosedShelfAndPastItsEnd() {
        val rows = List(12) { row("t$it", at = 100L - it) }.toTypedArray()
        assertEquals(listOf("t5"), list(*rows) { copy(launched = LaunchedSlice(openRows = setOf("t5"))) }.rows.map { it.thread.id })
        val open = list(*rows, isOpen = true) { copy(launched = LaunchedSlice(openRows = setOf("t11"))) }
        assertEquals(List(10) { "t$it" } + "t11", open.rows.map { it.thread.id })
    }

    private companion object { val ALL_CALLS = si.goat.mobile.features.threads.ThreadListActionCall.entries.toSet() }
}
