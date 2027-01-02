package ai.trygoat.bridge.access

import android.accessibilityservice.AccessibilityService.GestureResultCallback
import android.accessibilityservice.GestureDescription
import android.graphics.Path
import android.graphics.PathMeasure
import ai.trygoat.bridge.MemoryControlStore
import ai.trygoat.bridge.control.BridgeControlState
import ai.trygoat.bridge.control.ControlStore
import ai.trygoat.bridge.control.Origin
import ai.trygoat.bridge.control.PausedBy
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.async
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.util.ReflectionHelpers

@RunWith(RobolectricTestRunner::class)
class FencedGestureTest {
    private val log = ArrayList<String>()
    private val control = BridgeControlState(MemoryControlStore())
    private val sent = ArrayList<Pair<GestureDescription, GestureResultCallback?>>()
    private var onDispatch: () -> Unit = {}
    private val touch = FencedGesture { gesture, callback ->
        sent += gesture to callback
        log += if (callback == null) "cancel" else "touch"
        onDispatch().also { onDispatch = {} }
        true
    }
    private val path = Path().apply {
        moveTo(5f, 900f)
        lineTo(5f, 100f)
    }

    private fun number(stroke: GestureDescription.StrokeDescription, name: String): Int = ReflectionHelpers.callInstanceMethod(stroke, name)

    private fun assertTakenBack() {
        assertEquals(listOf("touch", "cancel"), log)
        val (first, second) = sent.map { it.first.getStroke(0) }
        assertNotEquals("it must not continue the touch", number(first, "getId"), number(second, "getContinuedStrokeId"))
        assertNotEquals("it must not start a new touch", -1, number(second, "getContinuedStrokeId"))
        assertFalse(second.willContinue())
    }

    @Test
    fun aTouchThatRunsToItsEndIsDone() = runTest {
        val run = async(start = CoroutineStart.UNDISPATCHED) { touch.run(path, 300, control.touchFence(0)) }
        sent.single().second!!.onCompleted(sent.single().first)
        assertTrue(run.await())
        control.pause(Origin.PERSON)
        assertEquals("a later pause has nothing to take back", listOf("touch"), log)
    }

    @Test
    fun aPauseTakesTheTouchBackAtOnceAndAResumeDoesNotReviveIt() = runTest {
        for (stop in listOf<() -> Unit>({ control.pause(Origin.HOST) }, { control.pause(Origin.PERSON) }, { control.revoke(Origin.PERSON) })) {
            log.clear()
            sent.clear()
            val fence = control.touchFence(control.snapshot().generation)
            val run = async(start = CoroutineStart.UNDISPATCHED) { touch.run(path, 3000, fence) }
            stop()
            assertTakenBack()
            control.resume(Origin.PERSON)
            control.allowAfterPairing()
            sent.first().second!!.onCompleted(sent.first().first)
            assertFalse(run.await())
            assertTrue(fence.isLost)
        }
    }

    @Test
    fun aPauseWhileAndroidTakesTheTouchIsNotLost() = runTest {
        // Android has the gesture only when the call returns, so the first cancel can come too early.
        onDispatch = {
            control.pause(Origin.PERSON)
            control.resume(Origin.PERSON)
        }
        assertFalse(touch.run(path, 3000, control.touchFence(0)))
        assertEquals(listOf("touch", "cancel", "cancel"), log)
    }

    @Test
    fun aPauseBeforeTheTouchSendsNothing() = runTest {
        val fence = control.touchFence(0)
        control.pause(Origin.PERSON)
        control.resume(Origin.PERSON)
        assertFalse(touch.run(path, 300, fence))
        assertTrue(log.isEmpty())
    }

    private val start = Path().apply { moveTo(5f, 900f) }

    @Test
    fun aHeldDragKeepsTheFingerDownForTheWholeHoldAndThenMoves() = runTest {
        val run = async(start = CoroutineStart.UNDISPATCHED) { touch.runHeld(start, 650, path, 300, control.touchFence(0)) }
        val hold = sent.single().first.getStroke(0)
        assertEquals(650, hold.duration)
        assertTrue("the finger stays down for the second part", hold.willContinue())
        assertTrue("it does not move while it holds", PathMeasure(hold.path, false).length == 0f)
        testScheduler.advanceTimeBy(600)
        testScheduler.runCurrent()
        assertEquals("the move waits for the end of the hold", listOf("touch"), log)
        sent[0].second!!.onCompleted(sent[0].first)
        testScheduler.runCurrent()
        assertEquals(listOf("touch", "touch"), log)
        val move = sent[1].first.getStroke(0)
        assertEquals("the same finger", number(hold, "getId"), number(move, "getContinuedStrokeId"))
        assertEquals(300, move.duration)
        assertFalse(move.willContinue())
        assertEquals(800f, PathMeasure(move.path, false).length, 0.5f)
        sent[1].second!!.onCompleted(sent[1].first)
        assertTrue(run.await())
        assertEquals("nothing to take back", listOf("touch", "touch"), log)
    }

    @Test
    fun aPauseDuringTheHoldTakesTheFingerAwayAndNeverMovesIt() = runTest {
        val fence = control.touchFence(0)
        val run = async(start = CoroutineStart.UNDISPATCHED) { touch.runHeld(start, 650, path, 300, fence) }
        control.pause(Origin.PERSON)
        assertEquals("at once, not at the end of the hold", listOf("touch", "cancel"), log)
        control.resume(Origin.PERSON)
        sent.first().second!!.onCompleted(sent.first().first)
        assertFalse(run.await())
        assertFalse("a resume does not bring the drag back", "touch" in log.drop(1))
    }

    @Test
    fun aPauseBetweenTheTwoPartsTakesTheFingerAway() = runTest {
        val run = async(start = CoroutineStart.UNDISPATCHED) { touch.runHeld(start, 650, path, 300, control.touchFence(0)) }
        sent.single().second!!.onCompleted(sent.single().first)
        // The hold is over and its listener may be gone, but the second part did not go out yet.
        control.pause(Origin.PERSON)
        control.resume(Origin.PERSON)
        assertFalse(run.await())
        assertFalse("the drag does not go on", "touch" in log.drop(1))
        assertEquals("cancel", log.last())
    }

    @Test
    fun aPauseDuringTheMoveTakesTheDragBack() = runTest {
        val run = async(start = CoroutineStart.UNDISPATCHED) { touch.runHeld(start, 650, path, 300, control.touchFence(0)) }
        sent.single().second!!.onCompleted(sent.single().first)
        testScheduler.runCurrent()
        control.revoke(Origin.PERSON)
        assertEquals(listOf("touch", "touch", "cancel"), log)
        assertFalse(run.await())
    }

    @Test
    fun aHeldFingerIsNotLeftDownWhenTheConnectionDropsOrAndroidRefusesTheMove() = runTest {
        val dropped = async(start = CoroutineStart.UNDISPATCHED) { touch.runHeld(start, 650, path, 300, control.touchFence(0)) }
        dropped.cancelAndJoin()
        assertEquals(listOf("touch", "cancel"), log)
        log.clear()
        sent.clear()
        val refused = async(start = CoroutineStart.UNDISPATCHED) { touch.runHeld(start, 650, path, 300, control.touchFence(0)) }
        sent.single().second!!.onCompleted(sent.single().first)
        testScheduler.runCurrent()
        sent[1].second!!.onCancelled(sent[1].first)
        assertFalse(refused.await())
        assertEquals("cancel", log.last())
    }

    @Test
    fun theEpochGrowsWithEachPauseAndRevokeOnly() {
        fun epoch() = control.snapshot().pauseEpoch
        assertEquals(0, epoch())
        control.pause(Origin.HOST)
        control.pause(Origin.PERSON)
        assertEquals("the person took over the same pause", 1, epoch())
        control.resume(Origin.PERSON)
        assertEquals(1, epoch())
        control.pause(Origin.PERSON)
        assertEquals(2, epoch())
        control.revoke(Origin.PERSON)
        control.allowAfterPairing()
        assertEquals(3, epoch())
    }

    @Test
    fun theFingerGoesUpBeforeThePauseIsSaved() = runTest {
        val slow = BridgeControlState(object : ControlStore {
            override fun load() = PausedBy.NOBODY to false
            override fun save(pausedBy: PausedBy, revoked: Boolean) {
                log += "saved"
            }
        })
        slow.addListener { _, _, _ -> log += "told" }
        val run = async(start = CoroutineStart.UNDISPATCHED) { touch.run(path, 3000, slow.touchFence(0)) }
        slow.pause(Origin.PERSON)
        assertFalse(run.await())
        assertEquals(listOf("touch", "cancel", "saved", "told"), log)
    }

    @Test
    fun aMultiTouchGestureDispatchesBothStrokesAndCancelsTogetherOnPause() = runTest {
        val second = Path().apply { moveTo(900f, 900f); lineTo(900f, 100f) }
        val run = async(start = CoroutineStart.UNDISPATCHED) { touch.runMulti(path, second, 300, control.touchFence(0)) }
        val gesture = sent.single().first
        assertEquals(2, gesture.strokeCount)
        sent.single().second!!.onCompleted(gesture)
        assertTrue(run.await())
        log.clear(); sent.clear()
        val fence = control.touchFence(control.snapshot().generation)
        val paused = async(start = CoroutineStart.UNDISPATCHED) { touch.runMulti(path, second, 3000, fence) }
        control.pause(Origin.PERSON)
        assertEquals(listOf("touch", "cancel"), log)
        assertFalse(paused.await())
        assertTrue(fence.isLost)
    }
}
