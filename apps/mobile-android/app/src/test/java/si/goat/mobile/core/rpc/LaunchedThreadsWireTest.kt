package si.goat.mobile.core.rpc

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.async
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.Beta26Computer
import si.goat.mobile.Beta26Computer.Companion.ENV
import si.goat.mobile.Beta26Computer.Companion.REMOTE
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.ffi.RustGroupCounts
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.launched.ChangedJobs
import si.goat.mobile.features.threads.launched.ExternalJobRef
import si.goat.mobile.features.threads.launched.GroupRead
import si.goat.mobile.features.threads.launched.ThreadReadPlan

/** What the thread sheet and the job sheet get from a computer, with `zero_idle_bootstrap/1` and with older ones. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class LaunchedThreadsWireTest {
    private val Beta26Computer.launched get() = checkNotNull(client.launchedThreads.value)
    private fun TestScope.computer(vararg can: String) = Beta26Computer.start(this) { put("capabilities", JSONArray(can.toList())) }
    private fun card(id: String, change: JSONObject.() -> Unit = {}) =
        JSONObject().put("id", id).put("title", id).put("status", "idle").put("appliedSeq", 3).apply(change)

    private fun Beta26Computer.rollups(nodeId: String? = null, seq: Int = 1, total: Int = 1475, latestSeq: Int = 812) = emit(
        JSONObject().put("type", "group_rollups").put("subId", "c").put("epoch", "e").put("seq", seq).put("reset", true).put("groupCount", 1)
            .put("totals", JSONObject()).apply { nodeId?.let { put("nodeId", it) } }.put(
                "rows",
                JSONArray().put(
                    JSONObject().put("groupKey", "g").put("kind", "thread").put("ownerThreadId", "lead").put("ownerNodeId", nodeId?.let { "node-$ENV" })
                        .put("total", total).put("running", 13).put("needsYou", 0).put("failedUnread", 0).put("unread", 42).put("latestSeq", latestSeq),
                ),
            ),
    )

    private fun Beta26Computer.sheetRequests() = bridge.sentRawTextFrames.map { JSONObject(it.second) }
        .filter { it.optString("type") == "subscribe_cards" && it.optString("subId").startsWith("sheet:") }

    private fun Beta26Computer.answerPage(vararg cards: JSONObject, before: String?, remaining: Int) {
        val subId = sheetRequests().last().getString("subId")
        emit(JSONObject().put("type", "cards_changed").put("subId", subId).put("cards", JSONArray(cards.toList())))
        val page = JSONObject().put("projectId", JSONObject.NULL).put("before", before ?: JSONObject.NULL).put("totalCount", 40).put("remaining", remaining)
        emit(JSONObject().put("type", "card_page").put("subId", subId).put("pages", JSONArray().put(page)))
    }

    @Test
    fun theCountsOfACoordinatorAreThoseOfItsComputersAndGoWithTheReset() = runTest(UnconfinedTestDispatcher()) {
        val computer = computer("zero_idle_bootstrap/1")
        computer.rollups()
        assertEquals(mapOf("$ENV::lead" to RustGroupCounts(1475, 13, 0, 42)), computer.launched.groupCounts.value.mapValues { it.value.counts })
        computer.rollups(nodeId = REMOTE, total = 25)
        assertEquals("threads on a linked machine count too", 1500L, computer.launched.groupCounts.value.getValue("$ENV::lead").counts.total)
        computer.emit(JSONObject().put("type", "cards_reset").put("subId", "c").put("machine", JSONObject().put("nodeId", REMOTE).put("name", "macmini")))
        assertEquals(1475L, computer.launched.groupCounts.value.getValue("$ENV::lead").counts.total)
    }

    @Test
    fun aSheetPageStaysOutOfTheThreadListAndOutOfTheSharedCursor() = runTest(UnconfinedTestDispatcher()) {
        val computer = computer("zero_idle_bootstrap/1")
        computer.rollups()
        val before = computer.client.workspace.value.threads
        val source = computer.launched.groupSources("$ENV::lead").single()
        val first = async { computer.launched.loadGroupPage(source, null) }
        runCurrent()
        val asked = computer.sheetRequests().single().getJSONObject("projectPage")
        assertEquals(
            mapOf("kind" to "group", "groupKey" to "g", "filter" to "all", "limit" to 25, "before" to JSONObject.NULL),
            asked.keys().asSequence().associateWith(asked::get),
        )
        computer.answerPage(card("old-1") { put("unread", true) }, card("old-2"), before = "c1", remaining = 1450)
        val page = (first.await() as CoreValueResult.Success).value
        assertEquals(listOf("old-1", "old-2"), page.threads.map { it.thread.title })
        assertEquals(listOf(true, false), page.threads.map { it.isUnread })
        assertEquals("c1" to 1450, page.nextCursor to page.remaining)
        assertEquals(before, computer.client.workspace.value.threads)
        assertTrue(computer.client.runtime.frames.cardPagesFor(ENV).isEmpty())
    }

    @Test
    fun aSheetOpenedAgainOnAnOlderComputerStartsWithTheFirstThreadsAgain() = runTest(UnconfinedTestDispatcher()) {
        val computer = computer("launch_pages/1")
        val held = JSONObject().put("projectId", JSONObject.NULL).put("parentThreadId", "lead").put("before", "c0").put("totalCount", 40).put("remaining", 30)
        computer.emit(JSONObject().put("type", "card_page").put("subId", "sub-cards").put("pages", JSONArray().put(held)))
        repeat(2) {
            val source = computer.launched.groupSources("$ENV::lead").single()
            val page = async { computer.launched.loadGroupPage(source, null) }
            runCurrent()
            val asked = computer.sheetRequests().last().getJSONObject("projectPage")
            assertEquals(listOf("children", "lead", true), listOf(asked.getString("kind"), asked.getString("parentThreadId"), asked.isNull("before")))
            computer.answerPage(card("old-1"), before = "c1", remaining = 5)
            page.await()
        }
        assertEquals(emptyList<Any>(), computer.launched.groupSources("$ENV::unknown"))
    }

    @Test
    fun aPageThatIsRefusedLostOrNeverAnsweredFails() = runTest(UnconfinedTestDispatcher()) {
        val computer = computer("zero_idle_bootstrap/1")
        computer.rollups()
        val source = computer.launched.groupSources("$ENV::lead").single()
        val refused = async { computer.launched.loadGroupPage(source, null) }
        runCurrent()
        val subId = computer.sheetRequests().last().getString("subId")
        computer.emit(JSONObject().put("type", "error").put("subId", subId).put("code", "invalid_request").put("message", "Unknown group."))
        assertEquals("invalid_request", (refused.await() as CoreValueResult.Failure).errorCode)
        val silent = async { computer.launched.loadGroupPage(source, null) }
        runCurrent()
        advanceTimeBy(21_000)
        assertTrue(silent.await() is CoreValueResult.Failure)
        val gaveUp = computer.sheetRequests().last().getString("subId")
        assertTrue(computer.bridge.sentRawTextFrames.any { it.second.contains("unsubscribe") && it.second.contains(gaveUp) })
    }

    private fun Beta26Computer.jobRequests() = bridge.sentRawTextFrames.count { it.second.contains("subscribe_external_jobs") }
    private fun Beta26Computer.jobs(vararg ids: String) = emit(
        JSONObject().put("type", "external_jobs").put("subId", "external-jobs-1").put("activeTotal", ids.size).put("pastTotal", 0).put("archivedTotal", 0)
            .put("changedJobIds", JSONArray(ids.toList())).put(
                "active",
                JSONArray(
                    ids.map { id ->
                        JSONObject().put("jobId", id).put("title", id).put("originClient", JSONObject().put("label", "Client").put("kind", "other"))
                            .put("updatedAt", Beta26Computer.AT).put("totalThreads", 8).put("runningThreads", 2).put("needsYouThreads", 0)
                            .put("failedThreads", 0).put("unreadThreads", 0)
                    },
                ),
            ),
    )

    @Test
    fun aComputerWithoutJobsIsNeverAskedForThemAndShowsNone() = runTest(UnconfinedTestDispatcher()) {
        val computer = computer("launch_pages/1")
        computer.hostStatus { }
        computer.jobs("a")
        assertEquals(0, computer.jobRequests())
        assertEquals(emptyList<Any>(), computer.launched.externalJobs.value.active)
    }

    @Test
    fun jobsAreAskedForOnceOnEachConnectionAndGoWhenTheComputerStopsHavingThem() = runTest(UnconfinedTestDispatcher()) {
        val computer = computer()
        repeat(2) { computer.hostStatus { put("externalJobs", true) } }
        assertEquals(1, computer.jobRequests())
        computer.jobs("a", "b")
        assertEquals(setOf("a", "b"), computer.launched.externalJobs.value.active.map { it.job.jobId }.toSet())
        computer.hostStatus { put("externalJobs", false) }
        assertEquals(emptyList<Any>(), computer.launched.externalJobs.value.active)
    }

    /** What a list drawn now reads of the coordinator: its groups, and one thread of it whose card ended at 3. */
    private fun Beta26Computer.drawn() = ThreadReadPlan(
        mapOf("$ENV::child" to 3L),
        launched.groupCounts.value.mapValues { (_, counted) -> GroupRead(counted.groups, mapOf("$ENV::child" to 3L)) },
    )

    @Test
    fun readingACoordinatorSendsTheRowThatWasOnScreenAndNoCallForItsThreads() = runTest(UnconfinedTestDispatcher()) {
        val computer = computer("zero_idle_bootstrap/1")
        computer.rollups()
        computer.rollups(nodeId = REMOTE, latestSeq = 90)
        computer.emit(JSONObject().put("type", "card_changed").put("subId", "s").put("card", card("child")))
        val plan = computer.drawn()
        // This arrives before the tap, but the list has not drawn it yet.
        computer.rollups(seq = 2, latestSeq = 900)
        val results = computer.launched.noteReads(plan).map { read -> async { read.send(1L) } }
        computer.pump()
        results.forEach { assertEquals(CoreActionResult.Accepted, it.await()) }
        val sent = computer.sent("mark_group_read")
        assertEquals("what was not on screen stays unread", listOf(812L, 90L), sent.map { it.getLong("untilSeq") })
        assertEquals(REMOTE, sent.last().getJSONObject("machine").getString("nodeId"))
        assertEquals(emptyList<JSONObject>(), computer.sent("mark_read"))
    }

    @Test
    fun aSingleThreadIsReadUpToTheCardOnScreen() = runTest(UnconfinedTestDispatcher()) {
        val computer = computer("launch_pages/1")
        computer.emit(JSONObject().put("type", "card_changed").put("subId", "s").put("card", card("child") { put("unread", true) }))
        val shown = computer.client.threadsListMetadata.value.getValue("$ENV::child").cardSequence
        computer.emit(JSONObject().put("type", "card_changed").put("subId", "s").put("card", card("child") { put("unread", true).put("appliedSeq", 20) }))
        val read = computer.launched.noteReads(ThreadReadPlan(mapOf("$ENV::child" to shown))).single()
        val result = async { read.send(1L) }
        computer.pump()
        assertEquals(CoreActionResult.Accepted, result.await())
        assertEquals(3L, computer.sent("mark_read").single().getLong("seq"))
        assertEquals("The news is still unread", 1, computer.client.workspace.value.threads.single { it.title == "child" }.unreadCount)
    }

    @Test
    fun anOlderComputerReadsThreadByThread() = runTest(UnconfinedTestDispatcher()) {
        val older = computer("launch_pages/1")
        older.rollups()
        older.emit(JSONObject().put("type", "card_changed").put("subId", "s").put("card", card("child")))
        assertEquals(listOf(null), older.launched.noteReads(older.drawn()).map { it.groupOwnerId })
        assertEquals(emptyList<Any>(), older.launched.groupSources("$ENV::lead"))
    }

    @Test
    fun aGroupOfAnyComputerThatIsAwayCanNotLookComplete() = runTest(UnconfinedTestDispatcher()) {
        val computer = computer("launch_pages/1")
        assertEquals("It sent everything", emptyList<Any>(), computer.launched.groupSources("$ENV::lead"))
        computer.client.runtime.attachedSockets.remove(ENV)
        val source = computer.launched.groupSources("$ENV::lead").single()
        assertTrue(source.isUnknown && computer.launched.loadGroupPage(source, null) is CoreValueResult.Failure)
        assertEquals(emptyList<Any>(), computer.sheetRequests())
    }

    @Test
    fun theFirstJobsOfAConnectionAskEveryOpenSheetToLoadAgain() {
        val held = LiveGroupsAndJobs({ emptyMap() }, { _, _ -> true })
        val seen = mutableListOf<ChangedJobs>()
        fun connect(socket: String) = JSONObject().put("externalJobs", true).let { held.take(ENV, socket, "host_status", it, it.toString()) }
        fun jobs(vararg changed: String) = JSONObject().put("type", "external_jobs").put("active", JSONArray()).put("activeTotal", 0).put("pastTotal", 1)
            .put("archivedTotal", 0).put("changedJobIds", JSONArray(changed.toList())).let { held.take(ENV, "s", "external_jobs", it, it.toString()) }
        runTest(UnconfinedTestDispatcher()) {
            backgroundScope.launch { held.changedJobs.collect { seen += it } }
            connect("one")
            jobs()
            jobs("a")
            jobs()
            held.disconnect(ENV)
            connect("two")
            jobs()
        }
        assertEquals(listOf(ChangedJobs(ENV, null), ChangedJobs(ENV, setOf("a")), ChangedJobs(ENV, null)), seen)
        assertTrue(ExternalJobRef(ENV, "past") in seen.last())
    }

    @Test
    fun whileTheComputerIsAwayItsGroupCanNotBeLoadedOrReadAndLooksThatWay() = runTest(UnconfinedTestDispatcher()) {
        val computer = computer("zero_idle_bootstrap/1")
        computer.rollups()
        val plan = computer.drawn()
        computer.client.runtime.attachedSockets.remove(ENV)
        val source = computer.launched.groupSources("$ENV::lead").single()
        assertTrue(computer.launched.loadGroupPage(source, null) is CoreValueResult.Failure)
        val reads = computer.launched.noteReads(plan)
        val group = reads.single { it.groupOwnerId != null }
        assertEquals("$ENV::lead", group.groupOwnerId)
        assertTrue(group.send(1L) is CoreActionResult.Unavailable)
        // The threads on this phone wait for the computer.
        for (single in reads - group) assertEquals(CoreActionResult.Accepted, single.send(1L))
        assertEquals(plan.groups.values.flatMap { it.threads.keys }.toSet(), computer.client.runtime.waitingReads.sequences.keys)
        assertEquals(emptyList<JSONObject>(), computer.sent("mark_group_read") + computer.sent("mark_read"))
    }

    @Test
    fun aGroupTheComputerRefusesIsNotAskedAgainWithoutANewTap() = runTest(UnconfinedTestDispatcher()) {
        val computer = computer("zero_idle_bootstrap/1")
        computer.rollups()
        computer.refuse("mark_group_read")
        val read = computer.launched.noteReads(computer.drawn()).single()
        val result = async { read.send(1L) }
        computer.pump()
        assertTrue(result.await() !is CoreActionResult.Accepted)
        advanceTimeBy(60_000)
        computer.pump()
        assertEquals(1, computer.sent("mark_group_read").size)
        assertNotNull(read.groupOwnerId)
    }

    @Test
    fun theCopyOfALinkedMachineIsUsedOnlyWhileTheMachineItselfIsAway() {
        val groups = LiveGroupsAndJobs({ mapOf("node_b" to "env_b") }, { _, _ -> true })
        fun counts(from: String, node: String?, total: Int) = JSONObject().put("type", "group_rollups").put("subId", "c").put("epoch", "e").put("seq", 1)
            .put("reset", true).put("groupCount", 1).put("totals", JSONObject()).apply { node?.let { put("nodeId", it) } }.put(
                "rows",
                JSONArray().put(
                    JSONObject().put("groupKey", "g").put("kind", "thread").put("ownerThreadId", "lead").put("total", total).put("running", 0).put("needsYou", 0)
                        .put("failedUnread", 0).put("unread", 0).put("latestSeq", 1),
                ),
            ).let { groups.take(from, "s", "group_rollups", it, it.toString()) }
        fun used() = groups.groupCounts.value.getValue("env_b::lead").groups.single().let { it.environmentId to it.group.counts.total }
        counts("env_a", "node_b", 5)
        counts("env_b", null, 6)
        assertEquals("env_b" to 6L, used())
        groups.disconnect("env_b")
        assertEquals("env_a" to 5L, used())
        counts("env_b", null, 6)
        assertEquals("env_b" to 6L, used())
    }
}
