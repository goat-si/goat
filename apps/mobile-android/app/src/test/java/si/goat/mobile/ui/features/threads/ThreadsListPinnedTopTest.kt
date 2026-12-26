package si.goat.mobile.ui.features.threads

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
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
import si.goat.mobile.features.threads.list.arrangeThreadsRows
import si.goat.mobile.features.threads.list.buildThreadListV2Partition
import si.goat.mobile.features.threads.list.pinnedRowMove
import si.goat.mobile.features.threads.list.planPinnedRowMove
import si.goat.mobile.features.threads.list.threadGroupsIndex
import si.goat.mobile.preview.PreviewGoatCoreClient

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

    @Test
    fun runningPinnedBotWorkStaysInPinnedWhileBotThreadsAreListed() {
        val threads = listOf(thread("bot-pin", pinned = true), thread("bot-other"))
        val meta = mapOf(
            "bot-pin" to meta("bot-pin").copy(botWorkKind = "coding", isCodingBotWork = true, hasActiveRun = true),
            "bot-other" to meta("bot-other").copy(botWorkKind = "coding", isCodingBotWork = true, hasActiveRun = true),
        )
        fun build(shown: Boolean) = buildThreadListV2Partition(
            ThreadListV2Input(threads = threads, metadataByThreadId = meta, nowEpochMs = NOW, showGoatBotThreads = shown),
        )
        val shown = build(shown = true)
        assertEquals(PINNED_HEADER, shown.keys().first())
        assertEquals("v2-thread:host-1:bot-pin", shown.keys()[1])
        assertEquals(1, shown.entries.filterIsInstance<ThreadListV2Entry.BotsFoldHeader>().single().count)
        assertEquals(listOf("bot-pin"), shown.rows().map { it.thread.id })

        val hidden = build(shown = false)
        assertFalse("Hidden bot work is no list thread", hidden.keys().contains(PINNED_HEADER))
        assertEquals(2, hidden.entries.filterIsInstance<ThreadListV2Entry.BotsFoldHeader>().single().count)
    }

    @Test
    fun pageOneKeepsOldPinnedThreads() {
        val threads = listOf(thread("pin-old", pinned = true, updated = 10L), thread("new-1", updated = 900L), thread("new-2", updated = 800L))
        val result = buildThreadListV2Partition(ThreadListV2Input(threads = threads, nowEpochMs = NOW, pageOneLimit = 2))
        assertEquals(listOf(PINNED_HEADER, "v2-thread:host-1:pin-old", THREADS_HEADER), result.keys().take(3))
        assertEquals(setOf("pin-old", "new-1", "new-2"), result.rows().mapTo(HashSet()) { it.thread.id })
    }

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
    fun moveUpAndDownPlanFromTheShownPinnedOrderAcrossMachines() {
        val (threads, meta) = moveFixture()
        val entries = partition(threads, meta).entries
        val move = pinnedRowMove(entries, threads, meta, ThreadHostAccessSnapshot())
        assertEquals("Shown pinned rows in list order, snoozed pins left out", listOf("a", "b", "c"), move.shown.map { it.id })
        assertEquals(setOf("a", "b", "c", "hidden-snoozed"), move.keysById.keys)

        // c goes above b (another machine): one key between a and b, never the hidden pin's key.
        val up = planPinnedRowMove("c", up = true, move = move)!!
        assertEquals(1, up.size)
        val (id, key) = up.single()
        assertEquals("c", id)
        assertTrue("$key sorts between a and b", key > "b" && key < "d" && key != "c")

        // a goes below b: one key between b and c.
        val down = planPinnedRowMove("a", up = false, move = move)!!.single()
        assertTrue(down.first == "a" && down.second > "d" && down.second < "f")

        assertEquals(emptyList<Pair<String, String>>(), planPinnedRowMove("a", up = true, move = move))
        assertEquals(emptyList<Pair<String, String>>(), planPinnedRowMove("c", up = false, move = move))
        assertNull(planPinnedRowMove("hidden-snoozed", up = true, move = move))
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
        const val PINNED_HEADER = "v2-pinned-header"
        const val PRIORITY_HEADER = "v2-priority-header"
        const val THREADS_HEADER = "v2-threads-header"
    }
}
