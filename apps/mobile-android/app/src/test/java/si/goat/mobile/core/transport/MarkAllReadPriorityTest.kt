package si.goat.mobile.core.transport

import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.async
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.Beta26Computer
import si.goat.mobile.Beta26Computer.Companion.ENV
import si.goat.mobile.Beta26Computer.Companion.REMOTE
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.ffi.RustReadMark
import si.goat.mobile.core.ffi.RustReadRoute
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.features.threads.ThreadsListActionsClient
import si.goat.mobile.features.threads.launched.ThreadReadPlan
import si.goat.mobile.features.threads.launched.launchedThread
import si.goat.mobile.features.threads.list.ThreadListV2Entry
import si.goat.mobile.features.threads.list.ThreadListV2Input
import si.goat.mobile.features.threads.list.ThreadRowAction
import si.goat.mobile.features.threads.list.ThreadsRowActionsController
import si.goat.mobile.features.threads.list.buildThreadListV2Partition

/** Mark all as read reaches the computer, and a thread that was read stays out of Priority. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class MarkAllReadPriorityTest {
    @Test
    fun aReadMadeWhileTheComputerIsAwayIsSentWhenItIsBack() = runTest(UnconfinedTestDispatcher()) {
        val computer = Beta26Computer.start(this)
        val card = JSONObject().put("id", "a").put("title", "a").put("status", "idle").put("unread", true).put("appliedSeq", 7)
        val cards = JSONObject().put("type", "cards_changed").put("subId", "sub-cards").put("cards", JSONArray().put(card))
        computer.emit(cards)
        computer.disconnect()
        runCurrent()
        val read = async { computer.client.markThreadsRead(listOf("$ENV::a"), 1L) }
        computer.pump()
        read.await()
        assertEquals(0, computer.sent("mark_read").size)
        val dials = computer.bridge.openedManagedSockets.size
        // The app dials again by itself.
        advanceTimeBy(60_000L)
        runCurrent()
        assertTrue(computer.bridge.openedManagedSockets.size > dials)
        computer.connect(ENV, epoch = 2L)
        computer.hello()
        computer.hostStatus {}
        computer.emit(cards)
        computer.pump()
        assertEquals(listOf(7L), computer.sent("mark_read").map { it.getLong("seq") })
    }

    private fun Beta26Computer.disconnect() {
        val socket = bridge.openedManagedSockets.last { it.first == ENV }.second.socketId
        bridge.emitChange(
            NativeClientChange(revision = 2L, kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = ENV, socketId = socket, attachmentEpoch = 1L, connected = false),
        )
    }

    /** The host was updated while the phone was away. Its status comes after its hello. */
    @Test
    fun aHostThatComesBackIsNotHeldToWhatItCouldNotDoBefore() = runTest(UnconfinedTestDispatcher()) {
        val computer = Beta26Computer.start(this)
        computer.hostStatus {}
        computer.cards("a", isLinked = true)
        val refused = async { computer.client.markThreadRead("$REMOTE::a", 1L) }
        computer.pump()
        assertTrue("${refused.await()}", refused.await() is CoreActionResult.Rejected)
        computer.disconnect()
        advanceTimeBy(60_000L)
        runCurrent()
        computer.connect(ENV, epoch = 2L)
        computer.hello()
        computer.relays("online")
        computer.cards("a", isLinked = true)
        val read = async { computer.client.markThreadRead("$REMOTE::a", 1L) }
        computer.pump()
        assertEquals(CoreActionResult.Accepted, read.await())
        assertEquals("an older host would take it for a thread of its own", 0, computer.sent("mark_read").size)
        assertEquals(emptyList<String>(), computer.unread())
        computer.hostStatus { put("remoteMarkRead", true) }
        computer.pump()
        assertEquals(listOf(REMOTE), computer.sent("mark_read").map { it.getJSONObject("machine").getString("nodeId") })
    }

    /** Its own threads need no status. */
    @Test
    fun aHostThatDoesNotForwardReadsNeverGetsOneOfALinkedMachine() = runTest(UnconfinedTestDispatcher()) {
        val computer = Beta26Computer.start(this)
        computer.cards("a", isLinked = true)
        computer.cards("b")
        for (id in listOf("$REMOTE::a", "$ENV::b")) {
            val read = async { computer.client.markThreadRead(id, 1L) }
            computer.pump()
            assertEquals(CoreActionResult.Accepted, read.await())
        }
        computer.emit(JSONObject().put("type", "cards_caught_up").put("subId", "sub-cards"))
        computer.hostStatus {}
        computer.pump()
        assertEquals(listOf("b"), computer.sent("mark_read").map { it.getString("threadId") })
    }

    /** A status that came before the hello of the same connection still counts, and so does the next one. */
    @Test
    fun theHelloOfAConnectionDoesNotUndoItsStatus() {
        val reads = WaitingReads({ 1L })
        fun frame(type: String, socket: String) = reads.onFrame(ENV, socket, type, JSONObject().put("type", type)) { true }
        frame("host_status", "s1")
        frame("phone_hello", "s1")
        assertEquals(false, reads.canForward(ENV))
        frame("phone_hello", "s2")
        assertEquals(true, reads.canForward(ENV))
        frame("host_status", "s2")
        assertEquals(false, reads.canForward(ENV))
    }

    /** Both connections are open for a moment when one replaces the other. */
    @Test
    fun aLateFrameOfTheOldConnectionDoesNotUndoTheStatusOfTheNewOne() {
        val reads = WaitingReads({ 1L })
        fun frame(type: String, socket: String, change: JSONObject.() -> Unit = {}) =
            reads.onFrame(ENV, socket, type, JSONObject().put("type", type).apply(change)) { true }
        reads.note(listOf("a", "b").map { RustReadMark("$REMOTE::$it", RustReadRoute(ENV, REMOTE), "macmini", it, 7L) })
        frame("host_status", "s2") { put("markReadMany", true); put("remoteMarkRead", true) }
        frame("cards_caught_up", "s1")
        reads.readyUnlessKnown(ENV, "s1", takesBatches = false)
        assertEquals("mark_read_many", reads.next().single().method)
    }

    /** The app closes before the computer is back. */
    @Test
    fun aWaitingReadIsSentAfterARestart() {
        val context = ApplicationProvider.getApplicationContext<android.content.Context>()
        fun mark(id: String, seq: Long) = RustReadMark("$ENV::$id", RustReadRoute(ENV, null), null, id, seq)
        val before = WaitingReads({ 1L }).apply { attach(context) }
        assertEquals(emptyList<String>(), before.note(listOf(mark("a", 7L), mark("b", 9L))))
        before.note(listOf(mark("b", 4L)))
        assertEquals("nobody is connected", 0, before.next().size)
        val after = WaitingReads({ 2L }).apply { attach(context) }
        assertEquals(mapOf("$ENV::a" to 7L, "$ENV::b" to 9L), after.sequences)
        after.onFrame(ENV, "s", "host_status", JSONObject().put("type", "host_status").put("markReadMany", true)) { true }
        val command = after.next().single()
        assertEquals("mark_read_many", command.method)
        after.finish(command, """{"markReadMany":{"failed":[]}}""", null) { read ->
            assertEquals("the cards change while the reads still cover them", read.size, after.sequences.size)
        }
        assertEquals(emptyMap<String, Long>(), WaitingReads({ 3L }).apply { attach(context) }.sequences)
    }

    /** Web: resolveThreadPriorityRank (threadListPriority.ts) gives a failed thread a place only while it is unread. */
    @Test
    fun aFailedThreadThatWasReadHasNoPlaceInPriority() {
        val failed = launchedThread("a", status = ThreadListStatus.FAILED)
        val list = buildThreadListV2Partition(ThreadListV2Input(threads = listOf(failed.thread), metadataByThreadId = mapOf(failed.thread.id to failed.metadata!!)))
        assertEquals(emptyMap<String, Boolean>(), list.priorityRootKeys)
    }

    @Test
    fun markAllAsReadCoversEveryPriorityRow() {
        val threads = (1..25).map { launchedThread("t$it", unread = true, sequence = 7L) }
        val list = buildThreadListV2Partition(ThreadListV2Input(threads = threads.map { it.thread }, metadataByThreadId = threads.associate { it.thread.id to it.metadata!! }))
        assertEquals(25, list.priorityMarkAllPlan.reads.threads.size)
    }

    private fun Beta26Computer.relays(state: String) = emit(
        JSONObject().put("type", "fleet_summary")
            .put("machines", JSONArray().put(JSONObject().put("nodeId", REMOTE).put("name", "macmini").put("state", state).put("path", "relay"))),
    )

    private fun Beta26Computer.cards(vararg ids: String, isLinked: Boolean = false, seq: Int = 7) = emit(
        JSONObject().put("type", "cards_changed").put("subId", "sub-cards").put(
            "cards",
            JSONArray(
                ids.map { id ->
                    JSONObject().put("id", id).put("title", id).put("status", "idle").put("unread", true).put("appliedSeq", seq)
                        .apply { if (isLinked) put("machine", JSONObject().put("nodeId", REMOTE).put("name", "macmini")) }
                },
            ),
        ),
    )

    private fun Beta26Computer.unread() = client.workspace.value.threads.filter { it.unreadCount > 0 }.map { it.title }

    /** The action of one row, with the linked machine back sooner than a machine that failed is asked again. */
    @Test
    fun readingOneThreadOfALinkedMachineThatIsAwayIsSentWhenItIsBack() = runTest(UnconfinedTestDispatcher()) {
        val computer = Beta26Computer.start(this)
        computer.hostStatus { put("remoteMarkRead", true) }
        computer.relays("offline")
        computer.cards("a", isLinked = true)
        computer.refuse("mark_read", "unavailable")
        val read = async { computer.client.markThreadRead("$REMOTE::a", 1L) }
        computer.pump()
        assertEquals(CoreActionResult.Accepted, read.await())
        assertEquals(emptyList<String>(), computer.unread())
        computer.accept("mark_read")
        computer.relays("online")
        computer.pump()
        val sent = computer.sent("mark_read")
        assertEquals(listOf(7L, 7L), sent.map { it.getLong("seq") })
        assertEquals(REMOTE, sent.last().getJSONObject("machine").getString("nodeId"))
    }

    @Test
    fun aHostThatCannotForwardAReadSaysSo() = runTest(UnconfinedTestDispatcher()) {
        val computer = Beta26Computer.start(this)
        computer.hostStatus {}
        computer.cards("a", isLinked = true)
        val read = async { computer.client.markThreadRead("$REMOTE::a", 1L) }
        computer.pump()
        assertTrue("${read.await()}", read.await() is CoreActionResult.Rejected)
        assertEquals(0, computer.sent("mark_read").size)
        assertEquals("it stays unread, as on the other devices", listOf("a"), computer.unread())
    }

    @Test
    fun aScreenThatClosesDoesNotHoldBackTheNextReads() = runTest(UnconfinedTestDispatcher()) {
        val computer = Beta26Computer.start(this)
        computer.answers["mark_read_many"] = { """{"markReadMany":{"failed":[]}}""" }
        computer.hostStatus { put("markReadMany", true) }
        computer.cards("a", "b", "c", "d")
        computer.hold("mark_read_many")
        val closed = launch { computer.client.markThreadsRead(listOf("$ENV::a", "$ENV::b"), 1L) }
        runCurrent()
        closed.cancel()
        runCurrent()
        computer.release("mark_read_many")
        val read = async { computer.client.markThreadsRead(listOf("$ENV::c", "$ENV::d"), 1L) }
        computer.pump()
        assertEquals(CoreActionResult.Accepted, read.await())
        assertEquals(2, computer.sent("mark_read_many").size)
        assertEquals(emptyList<String>(), computer.unread())
    }

    @Test
    fun aThreadMarkedUnreadLosesTheReadThatWaited() = runTest(UnconfinedTestDispatcher()) {
        val computer = Beta26Computer.start(this)
        computer.hostStatus { put("remoteMarkRead", true) }
        computer.relays("offline")
        computer.cards("a", isLinked = true)
        computer.refuse("mark_read", "unavailable")
        val read = async { computer.client.markThreadsRead(listOf("$REMOTE::a"), 1L) }
        computer.pump()
        read.await()
        val listed = buildThreadListV2Partition(
            ThreadListV2Input(
                threads = computer.client.workspace.value.threads, metadataByThreadId = computer.client.runtime.frames.threadsListMetadata.value,
                nowEpochMs = Beta26Computer.NOW_MS, settledShelfExpanded = true,
            ),
        )
        val row = listed.entries.filterIsInstance<ThreadListV2Entry.ThreadRow>().single()
        ThreadsRowActionsController(computer.client as ThreadsListActionsClient, backgroundScope) { 0L }.performAction(ThreadRowAction.MarkUnread, row, null)
        computer.accept("mark_read")
        computer.relays("online")
        computer.pump()
        assertEquals("nothing goes out after the mark", 1, computer.sent("mark_read").size)
    }

    /** A call for a whole group can go first, and the screen can close during it. */
    @Test
    fun aNotedReadGoesOutAlsoWhenNobodyAsksForItsAnswer() = runTest(UnconfinedTestDispatcher()) {
        val computer = Beta26Computer.start(this)
        computer.hostStatus {}
        computer.cards("a")
        checkNotNull(computer.client.launchedThreads.value).noteReads(ThreadReadPlan(mapOf("$ENV::a" to 7L)))
        computer.pump()
        assertEquals(1, computer.sent("mark_read").size)
        assertEquals(emptyList<String>(), computer.unread())
    }
}
