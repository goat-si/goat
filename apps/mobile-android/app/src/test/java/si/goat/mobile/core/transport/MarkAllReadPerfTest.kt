package si.goat.mobile.core.transport

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.async
import kotlinx.coroutines.test.UnconfinedTestDispatcher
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
import si.goat.mobile.features.threads.list.ThreadListV2Input
import si.goat.mobile.features.threads.list.buildThreadListV2Partition

/** 2,000 threads, 500 of them unread. Prints what the list and Mark all as read cost, and holds the counts that must not grow. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class MarkAllReadPerfTest {
    private fun milliseconds(body: () -> Unit): Double { val start = System.nanoTime(); body(); return (System.nanoTime() - start) / 1e6 }
    private fun median(runs: Int, body: () -> Unit) = List(runs) { milliseconds(body) }.sorted()[runs / 2]

    /** Requests for a list or a page of it. */
    private fun lists(computer: Beta26Computer) = computer.bridge.sentRawTextFrames.count { "subscribe_cards" in it.second } +
        computer.bridge.sentSubscriptions.count { "cards" in it.toString() }

    @Test
    fun twoThousandThreadsWithFiveHundredUnread() = runTest(UnconfinedTestDispatcher()) {
        val computer = Beta26Computer.start(this)
        computer.answers["mark_read_many"] = { """{"markReadMany":{"failed":[]}}""" }
        computer.hostStatus { put("markReadMany", true) }
        fun card(index: Int, seq: Int = 7) = JSONObject().put("id", "t$index").put("title", "t$index at $seq").put("status", "idle").put("unread", index % 4 == 0)
            .put("appliedSeq", seq).put("createdAt", "2026-12-24T08:00:00Z")
        fun emit(cards: List<JSONObject>) = computer.emit(JSONObject().put("type", "cards_changed").put("subId", "sub-cards").put("cards", JSONArray(cards)))
        val load = milliseconds { (0 until 2_000).map { card(it) }.chunked(200).forEach(::emit) }
        val threads = computer.client.workspace.value.threads
        assertEquals(2_000, threads.size)
        val input = ThreadListV2Input(threads = threads, metadataByThreadId = computer.client.runtime.frames.threadsListMetadata.value, nowEpochMs = Beta26Computer.NOW_MS)
        repeat(20) { buildThreadListV2Partition(input) }
        val layout = median(25) { buildThreadListV2Partition(input) }
        var seq = 8
        /** One card of the computer changes, up to the list that shows it. */
        fun oneCardChanges() = median(25) {
            emit(listOf(card(1, ++seq)))
            assertEquals("t1 at $seq", computer.client.workspace.value.threads.first { it.id == "$ENV::t1" }.title)
        }
        val oneCard = oneCardChanges()
        val before = lists(computer)
        val unread = threads.filter { it.unreadCount > 0 }.map { it.id }
        assertEquals(500, unread.size)
        val tap = milliseconds {
            val read = async { computer.client.markThreadsRead(unread, 1L) }
            computer.pump()
            read.getCompleted()
        }
        val commands = computer.sent("mark_read_many").size + computer.sent("mark_read").size
        val left = computer.client.workspace.value.threads.count { it.unreadCount > 0 }
        val asked = lists(computer) - before
        // The same threads have news again, and the computer does not answer the next tap yet.
        (0 until 2_000 step 4).map { card(it, 9) }.chunked(200).forEach(::emit)
        computer.hold("mark_read_many")
        val waiting = async { computer.client.markThreadsRead(unread, 1L) }
        runCurrent()
        val shown = computer.client.workspace.value.threads.count { it.unreadCount > 0 }
        val oneCardWhileReadsWait = oneCardChanges()
        assertTrue("the reads still wait", waiting.isActive)
        computer.release("mark_read_many")
        waiting.getCompleted()
        println("PERF load=%.2f layout=%.2f oneCard=%.2f oneCardWhileReadsWait=%.2f tap=%.2f commands=%d stillUnread=%d listRequests=%d"
            .format(load, layout, oneCard, oneCardWhileReadsWait, tap, commands, left, asked))
        assertEquals("one command for the computer", 1, commands)
        assertEquals(0, left)
        assertEquals("a waiting read shows as read", 0, shown)
    }
}
