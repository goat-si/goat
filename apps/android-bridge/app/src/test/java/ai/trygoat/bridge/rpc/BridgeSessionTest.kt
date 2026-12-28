package ai.trygoat.bridge.rpc

import ai.trygoat.bridge.Rig
import ai.trygoat.bridge.control.Origin
import ai.trygoat.bridge.net.BridgeTransport
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.CoroutineScope
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
class BridgeSessionTest {
    private val sent = ArrayList<JSONObject>()
    private val link = object : BridgeTransport.Link {
        override fun send(text: String) = sent.add(JSONObject(text))
        override fun close() = Unit
    }
    private var answered = 0

    private fun TestScope.session(rig: Rig) = BridgeSession(
        CoroutineScope(backgroundScope.coroutineContext + UnconfinedTestDispatcher(testScheduler)),
        link,
        rig.dispatcher,
        { 5 },
    ) { answered++ }

    private fun ids() = sent.map { it.optString("id") }

    @Test
    fun aPauseOvertakesRunningWork() = runTest {
        val rig = Rig()
        val session = session(rig)
        // The screenshot waits for the overlay to disappear, and the pause arrives in that moment.
        session.onText("""{"id":"shot","op":"screenshot","params":{}}""")
        session.onText("""{"id":"next","op":"tap","params":{"x":5,"y":500}}""")
        session.onText("""{"id":"pause","op":"control_state","params":{"action":"pause"}}""")
        assertEquals(listOf("pause"), ids())
        advanceTimeBy(1000)
        assertEquals(listOf("pause", "shot", "next"), ids())
        assertTrue(sent.drop(1).all { it.getJSONObject("error").getString("code") == "paused" })
        assertTrue(rig.touches.isEmpty())
        assertEquals("suppress false", rig.device.log.last())
        assertEquals(1, answered)
    }

    @Test
    fun aRequestThatWaitedThroughAPauseAndAResumeDoesNotRun() = runTest {
        val rig = Rig()
        val session = session(rig)
        session.onText("""{"id":"shot","op":"screenshot","params":{}}""")
        for ((index, op) in listOf(
            """"op":"tap","params":{"x":5,"y":500}""",
            """"op":"swipe","params":{"x1":5,"y1":900,"x2":5,"y2":500,"durationMs":300}""",
            """"op":"press","params":{"key":"back"}""",
            """"op":"open_app","params":{"packageName":"com.example.notes"}""",
        ).withIndex()) {
            session.onText("""{"id":"old$index",$op}""")
        }
        rig.control.pause(Origin.PERSON)
        rig.control.resume(Origin.PERSON)
        session.onText("""{"id":"look","op":"observe"}""")
        session.onText("""{"id":"new","op":"tap","params":{"x":5,"y":500},"pauseEpoch":1}""")
        // It left the computer before the pause and arrives only now.
        session.onText("""{"id":"late","op":"tap","params":{"x":5,"y":500},"pauseEpoch":0}""")
        advanceTimeBy(5000)
        val codes = sent.associate { it.getString("id") to (it.optJSONObject("error")?.getString("code") ?: "ok") }
        for (old in listOf("old0", "old1", "old2", "old3", "late")) assertEquals(old, "stale_snapshot", codes[old])
        assertEquals("ok", codes["look"])
        assertEquals("ok", codes["new"])
        assertEquals(listOf("tap 5 500"), rig.touches)
        assertFalse(rig.device.log.any { it.startsWith("open") })
    }

    @Test
    fun aFullQueueSaysBusy() = runTest {
        val session = session(Rig())
        repeat(40) { session.onText("""{"id":"s$it","op":"screenshot"}""") }
        val busy = sent.filter { it.getJSONObject("error").getString("code") == "busy" }
        assertEquals(7, busy.size)
        assertTrue(busy.all { it.getJSONObject("error").getBoolean("retryable") })
    }

    @Test
    fun aClosedSessionStopsWaitingWork() = runTest {
        val rig = Rig()
        val session = session(rig)
        session.onText("""{"id":"shot","op":"screenshot"}""")
        session.onText("""{"id":"next","op":"tap","params":{"x":5,"y":500}}""")
        session.close()
        advanceTimeBy(1000)
        assertTrue(rig.touches.isEmpty())
        assertEquals("the overlay is back", "suppress false", rig.device.log.last())
    }

    @Test
    fun badMessagesGetAnAnswer() = runTest {
        val session = session(Rig())
        session.onText("nonsense")
        session.onText("""{"id":"r1"}""")
        assertEquals(listOf("", "r1"), ids())
        assertTrue(sent.all { it.getJSONObject("error").getString("code") == "invalid_request" })
    }
}

