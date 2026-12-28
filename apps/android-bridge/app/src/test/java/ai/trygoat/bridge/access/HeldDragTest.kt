package ai.trygoat.bridge.access

import android.accessibilityservice.GestureDescription
import android.graphics.PathMeasure
import ai.trygoat.bridge.Rig
import ai.trygoat.bridge.code
import ai.trygoat.bridge.control.Origin
import ai.trygoat.bridge.rpc.BridgeWire
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.async
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.util.ReflectionHelpers

/** A drag from the text of the request to the gestures that Android gets, with the real service. */
@OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
class HeldDragTest {
    private val service = Robolectric.buildService(DeviceControlAccessibilityService::class.java).create().get()
    private val gestures get() = shadowOf(service).gesturesDispatched
    private val rig = Rig().apply {
        device.onSwipe = { (x1, y1, x2, y2, duration, hold), fence -> service.swipe(x1, y1, x2, y2, duration, hold, fence) }
    }

    private operator fun List<Int>.component6() = this[5]

    private fun TestScope.drag() = async(start = CoroutineStart.UNDISPATCHED) {
        val wire = """{"id":"d","op":"swipe","params":{"x1":100,"y1":900,"x2":100,"y2":300,"durationMs":300,"holdMs":450}}"""
        JSONObject(rig.dispatcher.dispatch(BridgeWire.parse(wire), "s1"))
    }

    private fun stroke(at: Int) = gestures[at].description().getStroke(0)
    private fun finish(at: Int) = gestures[at].callback()!!.onCompleted(gestures[at].description())
    private fun id(stroke: GestureDescription.StrokeDescription, name: String): Int = ReflectionHelpers.callInstanceMethod(stroke, name)

    @Test
    fun holdMsRestsAndThenMovesTheSameFinger() = runTest {
        val answer = drag()
        assertEquals(1, gestures.size)
        assertEquals(450, stroke(0).duration)
        assertTrue(stroke(0).willContinue())
        assertEquals(0f, PathMeasure(stroke(0).path, false).length)
        finish(0)
        runCurrent()
        assertEquals(2, gestures.size)
        assertEquals(300, stroke(1).duration)
        assertEquals(id(stroke(0), "getId"), id(stroke(1), "getContinuedStrokeId"))
        assertFalse(stroke(1).willContinue())
        assertEquals(600f, PathMeasure(stroke(1).path, false).length, 0.5f)
        finish(1)
        assertTrue(answer.await().getBoolean("ok"))
    }

    @Test
    fun aPauseBeforeTheMoveNeverSendsTheMove() = runTest {
        for (afterTheHold in listOf(false, true)) {
            val before = gestures.size
            val answer = drag()
            if (afterTheHold) finish(before)
            rig.control.pause(Origin.PERSON)
            rig.control.resume(Origin.PERSON)
            assertEquals("gesture_failed", answer.await().code)
            val sent = (before until gestures.size).map(::stroke)
            assertTrue("nothing moves: $afterTheHold", sent.all { PathMeasure(it.path, false).length == 0f })
            assertTrue("the finger is taken away", sent.size >= 2 && !sent.last().willContinue())
        }
    }
}
