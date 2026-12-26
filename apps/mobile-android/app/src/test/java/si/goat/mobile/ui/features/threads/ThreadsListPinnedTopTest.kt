package si.goat.mobile.ui.features.threads

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.features.threads.PendingThreadDraft
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.features.threads.list.ThreadHostAccessSnapshot
import si.goat.mobile.features.threads.list.ThreadListV2Entry
import si.goat.mobile.features.threads.list.ThreadListV2Input
import si.goat.mobile.features.threads.list.ThreadListV2PartitionResult
import si.goat.mobile.features.threads.list.arrangeThreadsRows
import si.goat.mobile.features.threads.list.buildThreadListV2Partition
import si.goat.mobile.features.threads.list.threadGroupsIndex

/**
 * Beta feedback 2026-12-26: pinned threads stand at the very top of the Threads list, above Priority, as on web
 * (apps/web/src/sidebar/sidebarPartitionCache.ts: a non-snoozed pinned thread is always in Pinned).
 */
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
    private fun ThreadListV2PartitionResult.rows() = entries.filterIsInstance<ThreadListV2Entry.ThreadRow>()

    @Test
    fun pinnedThreadsStandAbovePriorityWithTheirOwnHeader() {
        val result = partition(
            threads = listOf(thread("p-approval"), thread("pin-1", pinned = true), thread("act-1")),
            meta = mapOf("p-approval" to meta("p-approval").copy(status = ThreadListStatus.APPROVAL)),
        )
        assertEquals(
            listOf(
                PINNED_HEADER,
                "v2-thread:host-1:pin-1",
                PRIORITY_HEADER,
                "v2-thread:host-1:p-approval",
                THREADS_HEADER,
                "v2-thread:host-1:act-1",
            ),
            result.keys(),
        )
    }

    @Test
    fun aPinnedPriorityThreadIsListedOnceInPinnedAndKeepsItsBadges() {
        val result = partition(
            threads = listOf(
                thread("pin-approval", pinned = true),
                thread("pin-unread", pinned = true),
                thread("pin-working", pinned = true),
                thread("p-working"),
            ),
            meta = mapOf(
                "pin-approval" to meta("pin-approval").copy(status = ThreadListStatus.APPROVAL, pinOrderKey = "a0"),
                "pin-unread" to meta("pin-unread").copy(hasUnseenCompletion = true, pinOrderKey = "a1"),
                "pin-working" to meta("pin-working").copy(status = ThreadListStatus.WORKING, pinOrderKey = "a2"),
                "p-working" to meta("p-working").copy(status = ThreadListStatus.WORKING),
            ),
        )
        assertEquals(
            listOf(
                PINNED_HEADER,
                "v2-thread:host-1:pin-approval",
                "v2-thread:host-1:pin-unread",
                "v2-thread:host-1:pin-working",
                PRIORITY_HEADER,
                "v2-thread:host-1:p-working",
            ),
            result.keys(),
        )
        val ids = result.visibleThreads.map { it.id }
        assertEquals("No thread is listed twice", ids.distinct(), ids)
        val rowsById = result.rows().associateBy { it.thread.id }
        assertEquals(ThreadListStatus.APPROVAL, rowsById.getValue("pin-approval").status)
        assertNotNull(rowsById.getValue("pin-approval").statusWord)
        assertTrue(rowsById.getValue("pin-unread").isUnread)
        assertEquals(ThreadListStatus.WORKING, rowsById.getValue("pin-working").status)
        assertTrue(listOf("pin-approval", "pin-unread", "pin-working").all { rowsById.getValue(it).isPinned })
        val priority = result.entries.filterIsInstance<ThreadListV2Entry.PriorityHeader>().single()
        assertEquals(1, priority.count)
        assertEquals(listOf("p-working"), priority.rowThreadIds)
        assertEquals(setOf("host-1:p-working"), result.priorityRootKeys.keys)
    }

    @Test
    fun aSnoozedPinnedThreadStaysInSnoozed() {
        val snoozed = meta("pin-snoozed").copy(snoozedUntilEpochMs = NOW + 60_000L, snoozedUntilLabel = "Today 18:00")
        val collapsed = partition(threads = listOf(thread("pin-snoozed", pinned = true), thread("act-1")), meta = mapOf("pin-snoozed" to snoozed))
        assertEquals(listOf("v2-thread:host-1:act-1", "v2-snoozed-shelf"), collapsed.keys())

        val expanded = partition(
            threads = listOf(thread("pin-snoozed", pinned = true), thread("pin-1", pinned = true)),
            meta = mapOf("pin-snoozed" to snoozed),
            snoozedExpanded = true,
        )
        assertEquals(
            listOf(PINNED_HEADER, "v2-thread:host-1:pin-1", "v2-snoozed-shelf", "v2-thread:host-1:pin-snoozed"),
            expanded.keys(),
        )
        assertTrue(expanded.rows().single { it.thread.id == "pin-snoozed" }.isSnoozed)
    }

    @Test
    fun pinnedOrderFollowsPinOrderKeyWithUnkeyedPinsAfterNewestFirst() {
        val result = partition(
            threads = listOf(
                thread("unkeyed-old", pinned = true),
                thread("keyed-b", pinned = true),
                thread("unkeyed-new", pinned = true),
                thread("keyed-a", pinned = true),
            ),
            meta = mapOf(
                "unkeyed-old" to meta("unkeyed-old").copy(createdAtEpochMs = 100L),
                "keyed-b" to meta("keyed-b").copy(pinOrderKey = "a1", status = ThreadListStatus.APPROVAL),
                "unkeyed-new" to meta("unkeyed-new").copy(createdAtEpochMs = 900L, hasUnseenCompletion = true),
                "keyed-a" to meta("keyed-a").copy(pinOrderKey = "a0"),
            ),
        )
        assertEquals(listOf("keyed-a", "keyed-b", "unkeyed-new", "unkeyed-old"), result.rows().map { it.thread.id })
        assertEquals(PINNED_HEADER, result.keys().first())
        assertEquals(listOf(false, true, true, true), result.rows().map { it.canMoveUp })
        assertEquals(listOf(true, true, true, false), result.rows().map { it.canMoveDown })
    }

    @Test
    fun aSettledPinnedThreadStaysInPinnedAsOnWeb() {
        val result = partition(
            threads = listOf(thread("pin-settled", pinned = true), thread("settled-1")),
            meta = mapOf(
                "pin-settled" to meta("pin-settled").copy(isSettled = true, settledEpochMs = 500L),
                "settled-1" to meta("settled-1").copy(isSettled = true, settledEpochMs = 600L),
            ),
        )
        assertEquals(listOf(PINNED_HEADER, "v2-thread:host-1:pin-settled", "v2-settled-shelf"), result.keys())
        assertEquals(1, result.settledTotalCount)
    }

    @Test
    fun headersAppearOnlyForSectionsThatHaveRows() {
        val onlyPinned = partition(threads = listOf(thread("pin-1", pinned = true)))
        assertEquals(listOf(PINNED_HEADER, "v2-thread:host-1:pin-1"), onlyPinned.keys())

        val onlyPriority = partition(
            threads = listOf(thread("p-1"), thread("act-1")),
            meta = mapOf("p-1" to meta("p-1").copy(status = ThreadListStatus.APPROVAL)),
        )
        assertEquals(listOf(PRIORITY_HEADER, "v2-thread:host-1:p-1", THREADS_HEADER, "v2-thread:host-1:act-1"), onlyPriority.keys())

        val neither = partition(threads = listOf(thread("act-1"), thread("act-2", updated = 2_000L)))
        assertFalse(neither.keys().any { it == PINNED_HEADER || it == PRIORITY_HEADER || it == THREADS_HEADER })

        val draft = PendingThreadDraft(key = "draft-1", title = "Draft", environmentId = "host-1", projectName = "goat")
        val pinnedAndDrafts = partition(threads = listOf(thread("pin-1", pinned = true), thread("act-1")), drafts = listOf(draft))
        assertEquals(
            listOf(PINNED_HEADER, "v2-thread:host-1:pin-1", THREADS_HEADER, "v2-pending:draft-1", "v2-thread:host-1:act-1"),
            pinnedAndDrafts.keys(),
        )
    }

    @Test
    fun unpinningReturnsAPriorityThreadToPriority() {
        val meta = mapOf("t" to meta("t").copy(status = ThreadListStatus.APPROVAL))
        val pinned = partition(threads = listOf(thread("t", pinned = true)), meta = meta)
        assertEquals(listOf(PINNED_HEADER, "v2-thread:host-1:t"), pinned.keys())
        val unpinned = partition(threads = listOf(thread("t")), meta = meta)
        assertEquals(listOf(PRIORITY_HEADER, "v2-thread:host-1:t"), unpinned.keys())
        assertFalse(unpinned.rows().single().isPinned)
    }

    @Test
    fun theMachineFilterAndSearchStillApplyToPinnedThreads() {
        val threads = listOf(thread("pin-here", pinned = true), thread("pin-there", pinned = true, envId = "host-2"))
        val meta = mapOf(
            "pin-here" to meta("pin-here").copy(status = ThreadListStatus.APPROVAL),
            "pin-there" to meta("pin-there", envId = "host-2"),
        )
        val scoped = partition(threads = threads, meta = meta, selectedMachineId = "host-1")
        assertEquals(listOf(PINNED_HEADER, "v2-thread:host-1:pin-here"), scoped.keys())

        val search = partition(threads = threads, meta = meta, searchQuery = "pin-here")
        assertEquals(listOf("pin-here"), search.rows().map { it.thread.id })
        assertTrue(search.rows().single().isPinned)
    }

    @Test
    fun threadGroupsStandAfterPinnedAndPriority() {
        val pinnedOnly = partition(threads = listOf(thread("pin-1", pinned = true), thread("act-1"))).entries
        assertEquals("Groups go below the pinned block, before Threads", 2, threadGroupsIndex(pinnedOnly))
        assertEquals(THREADS_HEADER, pinnedOnly[threadGroupsIndex(pinnedOnly)].key)

        val both = partition(
            threads = listOf(thread("pin-1", pinned = true), thread("p-1")),
            meta = mapOf("p-1" to meta("p-1").copy(status = ThreadListStatus.APPROVAL)),
        ).entries
        assertEquals("Groups go below Pinned and Priority", both.size, threadGroupsIndex(both))
    }

    @Test
    fun theArrangeSheetListsSettledPinnedThreadsTheListShowsInPinned() {
        val threads = listOf(thread("pin-settled", pinned = true), thread("pin-1", pinned = true), thread("settled-1"))
        val meta = mapOf(
            "pin-settled" to meta("pin-settled").copy(isSettled = true, pinOrderKey = "a1"),
            "pin-1" to meta("pin-1").copy(pinOrderKey = "a0"),
            "settled-1" to meta("settled-1").copy(isSettled = true),
        )
        val rows = arrangeThreadsRows(threads, meta, ThreadHostAccessSnapshot(), emptyList(), NOW)
        assertEquals(listOf("pin-1", "pin-settled"), rows.pinned.map { it.id })
        assertEquals("A settled unpinned thread stays on its shelf", emptyList<String>(), rows.unpinned.map { it.id })
        assertEquals(partition(threads, meta).rows().filter { it.isPinned }.map { it.thread.id }, rows.pinned.map { it.id })
    }

    private companion object {
        const val NOW = 10_000L
        const val PINNED_HEADER = "v2-pinned-header"
        const val PRIORITY_HEADER = "v2-priority-header"
        const val THREADS_HEADER = "v2-threads-header"
    }
}
