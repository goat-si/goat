package si.goat.mobile.features.bots.face

import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.saveable.SaverScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.currentTime
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

/** The clock of a moving face, with an engine that writes down its calls and a screen that ticks by hand. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class BotFaceMotionTest {
    private val engines = FakeBotFaceEngines()
    private val arbiter = BotFaceArbiter()
    private var nanos = 0L
    private val screen = BroadcastFrameClock()
    private var clock: Job? = null

    private fun motion(seed: String = "bot") = BotFaceMotion("goat", seed, arbiter, engines::open, engines::rule) { nanos }

    private fun wish(
        state: BotFaceState = BotFaceState.IDLE, sizeDp: Float = 96f, place: BotFacePlace = BotFacePlace.HERO, canMove: Boolean = true,
        failedAtMs: Long? = null,
    ) = BotFaceWish(state, sizeDp, place, sinceMs = null, canMove = canMove, failedAtMs = failedAtMs)

    private fun TestScope.start(motion: BotFaceMotion) {
        clock = backgroundScope.launch(screen) { motion.run() }
        runCurrent()
    }

    /** Lets [ms] pass, and one display frame when somebody asked for it. Returns whether one did. */
    private fun TestScope.tick(periodNanos: Long): Boolean {
        nanos += periodNanos
        val target = nanos / 1_000_000
        if (target > currentTime) advanceTimeBy(target - currentTime)
        runCurrent()
        val asked = screen.hasAwaiters
        screen.sendFrame(nanos)
        runCurrent()
        return asked
    }

    @Test fun aNewEngineGivesItsPictureBeforeTheFirstStep() = runTest {
        val motion = motion()
        motion.update(wish())
        assertEquals(listOf("frame"), engines.moving.single().calls)
        assertEquals(1L, motion.pictures)
        start(motion)
        tick(16_666_667)
        assertEquals(listOf(0.0), engines.moving.single().steps)
    }

    @Test fun everyScreenRateDrawsAtMostTheRateOfTheSize() = runTest {
        for ((hz, sizeDp, expected) in listOf(
            Triple(60, 96f, 60), Triple(90, 96f, 45), Triple(120, 96f, 60), Triple(144, 96f, 48),
            Triple(60, 40f, 30), Triple(90, 40f, 30), Triple(120, 40f, 30),
        )) {
            engines.opened.clear()
            val motion = motion("${hz}Hz")
            motion.update(wish(sizeDp = sizeDp))
            start(motion)
            val period = 1_000_000_000L / hz
            // Two seconds, with frame times that wander by 0.2 ms.
            repeat(hz * 2) { tick(period + if (it % 2 == 0) 200_000 else -200_000) }
            val perSecond = engines.moving.single().steps.size / 2.0
            assertEquals("$hz Hz at $sizeDp dp", expected.toDouble(), perSecond, 1.0)
            motion.leave()
            clock?.cancel()
            runCurrent()
        }
    }

    @Test fun aRestAsksForNoFrameAndCountsInFull() = runTest {
        val motion = motion()
        motion.update(wish())
        start(motion)
        tick(16_666_667)
        val engine = engines.moving.single()
        engine.restMs = 1_500.0
        tick(16_666_667)
        val drawn = motion.pictures
        engine.steps.clear()
        repeat(80) { assertFalse("frame $it of the rest", tick(16_666_667)) }
        assertEquals(drawn, motion.pictures)
        repeat(12) { tick(16_666_667) }
        // 1500 ms of rest, then the next display frame.
        assertEquals(1_500.0, engine.steps.first(), 20.0)
    }

    @Test fun aTapEndsARestAtOnceAndTheEngineHearsOfTheRestFirst() = runTest {
        val motion = motion()
        motion.update(wish())
        start(motion)
        tick(16_666_667)
        val engine = engines.moving.single()
        engine.restMs = 60_000.0
        tick(16_666_667)
        repeat(30) { tick(16_666_667) }
        engine.calls.clear()
        motion.tap()
        runCurrent()
        assertEquals(listOf("advance 500", "tap"), engine.calls)
        assertTrue(tick(16_666_667))
    }

    @Test fun losingTheScreenStopsTheEngineAndEndsTheClock() = runTest {
        val motion = motion()
        motion.update(wish())
        start(motion)
        tick(16_666_667)
        motion.update(wish(canMove = false))
        assertTrue(engines.moving.isEmpty())
        assertEquals(0, motion.turn)
        tick(16_666_667)
        assertFalse(tick(16_666_667))
        assertTrue(clock!!.isCompleted)
    }

    @Test fun leavingClosesTheEngine() {
        val motion = motion()
        motion.update(wish())
        motion.leave()
        assertTrue(engines.unclosed.isEmpty())
        assertEquals(null, arbiter.owner)
    }

    @Test fun leavingAfterItStoppedClosesTheEngineToo() {
        val motion = motion()
        motion.update(wish())
        motion.update(wish(canMove = false))
        assertEquals(1, engines.unclosed.size)
        motion.leave()
        assertTrue(engines.unclosed.isEmpty())
    }

    @Test fun aFaceThatComesBackGoesOnWithItsEngineFromTheStillPicture() {
        val motion = motion()
        motion.update(wish())
        val engine = engines.moving.single()
        motion.update(wish(canMove = false))
        assertTrue(engines.moving.isEmpty())
        engine.calls.clear()
        nanos += 1_000_000_000
        motion.update(wish())
        assertEquals(listOf("advance 1000", "state IDLE", "size 96.0", "frame"), engine.calls)
        assertEquals(1, engines.opened.size)
    }

    @Test fun anotherPlaceOfTheSameBotGoesOnWithTheEngine() {
        val row = motion()
        val header = motion()
        row.update(wish(BotFaceState.WORKING, 34f, BotFacePlace.LIST))
        header.update(wish(BotFaceState.WORKING, 34f, BotFacePlace.HEADER))
        assertEquals(1, engines.opened.size)
        row.leave()
        assertEquals("the header still uses it", 1, engines.moving.size)
        header.leave()
        assertTrue(engines.unclosed.isEmpty())
    }

    @Test fun theScreenKeepsOneEngine() {
        val first = motion("first")
        val second = motion("second")
        first.update(wish())
        first.update(wish(canMove = false))
        second.update(wish())
        assertEquals(listOf("second"), engines.unclosed.map { it.seed })
        second.update(wish(canMove = false))
        first.update(wish())
        assertEquals(listOf("first"), engines.unclosed.map { it.seed })
    }

    @Test fun manyFacesHaveOneEngine() {
        val faces = List(100) { motion("bot $it") }
        faces.forEach { it.update(wish(sizeDp = 34f, place = BotFacePlace.LIST)) }
        assertEquals(1, engines.moving.size)
        assertEquals("bot 99", engines.moving.single().seed)
        assertEquals(1, engines.unclosed.size)
    }

    @Test fun stillPlacesAndSmallFacesNeverMove() {
        motion().update(wish(place = BotFacePlace.STILL))
        motion().update(wish(sizeDp = 20f, place = BotFacePlace.LIST))
        assertTrue(engines.opened.isEmpty())
    }

    @Test fun aChangeThatWinsTheMotionPlaysFromTheStateBefore() {
        val working = motion("working")
        val sleeper = motion("sleeper")
        working.update(wish(BotFaceState.WAITING))
        sleeper.update(wish(BotFaceState.SLEEPING))
        sleeper.update(wish(BotFaceState.WORKING))
        val engine = engines.moving.single()
        assertEquals("sleeper", engine.seed)
        assertEquals(listOf("state WORKING", "frame"), engine.calls)
    }

    @Test fun theFirstTouchTakesTheMotionAndIsNotLost() {
        val working = motion("working")
        val idle = motion("idle")
        working.update(wish(BotFaceState.WORKING))
        idle.update(wish(BotFaceState.IDLE))
        assertEquals("working", engines.moving.single().seed)
        idle.dragStart()
        val engine = engines.moving.single()
        assertEquals("idle", engine.seed)
        assertEquals(listOf("frame", "dragStart"), engine.calls)
    }

    @Test fun touchKeepsTheMotionUntilThreeSecondsAfterTheLastInput() = runTest {
        val working = motion("working")
        val idle = motion("idle")
        working.update(wish(BotFaceState.WORKING))
        idle.update(wish(BotFaceState.IDLE))
        idle.dragStart()
        engines.moving.single().restMs = 60_000.0
        start(idle)
        // A finger that holds still is still a touch.
        repeat(300) { tick(16_666_667) }
        assertEquals("idle", engines.moving.single().seed)
        idle.dragEnd()
        repeat(174) { tick(16_666_667) }
        assertEquals("idle", engines.moving.single().seed)
        repeat(12) { tick(16_666_667) }
        assertEquals("working", engines.moving.single().seed)
    }

    @Test fun aFailedRowThatScrollsBackDoesNotShakeAgain() = runTest {
        val saver = BotFaceMotion.saver { motion() }
        fun scrolledBack(from: BotFaceMotion): BotFaceMotion {
            val saved = with(saver) { SaverScope { true }.save(from) }
            from.leave()
            return checkNotNull(saver.restore(checkNotNull(saved)))
        }
        val failed = wish(BotFaceState.FAILED, 34f, BotFacePlace.LIST)
        val row = motion()
        row.update(failed)
        start(row)
        engines.moving.single().restMs = 3_600_000.0
        repeat(4) { tick(16_666_667) }
        val back = scrolledBack(row)
        back.update(failed)
        assertTrue(engines.moving.isEmpty())
        assertFalse("it has no picture of its own yet", back.showsLastPicture)
        // Work since then makes the next failure a new one.
        back.update(wish(BotFaceState.WORKING, 34f, BotFacePlace.LIST))
        back.update(failed)
        assertEquals(1, engines.moving.size)
    }

    private fun row(state: BotFaceState, failedAtMs: Long? = null) = wish(state, 34f, BotFacePlace.LIST, failedAtMs = failedAtMs)

    /** A row that has shaken its head for the failure at [failedAtMs]. */
    private fun TestScope.shakenRow(failedAtMs: Long): BotFaceMotion = motion().also { row ->
        row.update(row(BotFaceState.FAILED, failedAtMs))
        start(row)
        engines.moving.single().restMs = 3_600_000.0
        repeat(4) { tick(16_666_667) }
        assertTrue(engines.moving.isEmpty())
    }

    @Test fun aLostConnectionIsNoNewFailure() = runTest {
        val row = shakenRow(failedAtMs = 5)
        assertTrue(row.showsLastPicture)
        row.update(row(BotFaceState.CONNECTING))
        assertFalse("the head comes up to connect", row.showsLastPicture)
        row.update(row(BotFaceState.FAILED, 5))
        assertTrue(engines.moving.isEmpty())
        assertFalse("the last picture is the connecting one", row.showsLastPicture)
    }

    @Test fun aComputerThatComesBackWithTheSameFailureIsNoNews() = runTest {
        val row = shakenRow(failedAtMs = 5)
        // Away, the face is a still one. Back, the state it had there shows for a moment.
        row.leave()
        row.update(row(BotFaceState.IDLE, 5))
        row.update(row(BotFaceState.FAILED, 5))
        assertTrue(engines.moving.isEmpty())
    }

    @Test fun aFailureThatHappenedMeanwhileShakes() = runTest {
        val row = shakenRow(failedAtMs = 5)
        row.update(row(BotFaceState.CONNECTING))
        row.update(row(BotFaceState.FAILED, 9))
        assertEquals(BotFaceState.FAILED, engines.moving.single().face)
    }

    @Test fun newsAboutTheSameFailureDoesNotShake() = runTest {
        val row = shakenRow(failedAtMs = 5)
        row.update(row(BotFaceState.FAILED, 7))
        assertTrue(engines.moving.isEmpty())
        assertTrue(row.showsLastPicture)
    }

    @Test fun aTouchLeavesTheHeadOfAFailedFaceDown() = runTest {
        val saver = BotFaceMotion.saver { motion() }
        val back = checkNotNull(saver.restore(5))
        back.update(wish(BotFaceState.FAILED, failedAtMs = 5))
        assertFalse(back.showsLastPicture)
        back.tap()
        start(back)
        engines.moving.single().restMs = 3_600_000.0
        repeat(200) { tick(16_666_667) }
        assertTrue(engines.moving.isEmpty())
        assertTrue(back.showsLastPicture)
    }

    /** The shaken head of a hero that the person taps, up to the middle of the move. */
    @Test fun aFailedFaceThatStopsInTheMiddleOfAMoveKeepsThePictureOfItsEnd() = runTest {
        val face = motion()
        face.update(wish(BotFaceState.FAILED, failedAtMs = 5))
        start(face)
        engines.moving.single().restMs = 3_600_000.0
        repeat(4) { tick(16_666_667) }
        assertTrue(face.showsLastPicture)
        face.tap()
        start(face)
        val engine = engines.moving.single()
        engine.restMs = 0.0
        repeat(4) { tick(16_666_667) }
        engine.calls.clear()
        face.update(wish(BotFaceState.FAILED, failedAtMs = 5, canMove = false))
        assertTrue(face.showsLastPicture)
        assertEquals("the move ends first", listOf("frame", "size 0.0"), engine.calls.takeLast(2))
        assertTrue(engine.calls.count { it == "advance 50" } * 50 >= 3_000)
    }

    @Test fun aLookOutlivesTheEngineThatWasAskedForIt() = runTest {
        val motion = motion()
        motion.update(wish())
        motion.lookAt(0f, -1f, 5_000)
        motion.update(wish(canMove = false))
        assertTrue(engines.moving.isEmpty())
        nanos += 1_000_000_000
        motion.update(wish())
        assertTrue("look 0.0 -1.0" in engines.moving.single().calls)
        motion.update(wish(canMove = false))
        engines.unclosed.single().calls.clear()
        nanos += 5_000_000_000
        motion.update(wish())
        assertFalse("it is over", "look 0.0 -1.0" in engines.moving.single().calls)
    }

    @Test fun aFailedFacePlaysOnceAndGivesTheMotionUp() = runTest {
        val row = motion("row")
        val failed = motion("failed")
        row.update(wish(BotFaceState.IDLE, 34f, BotFacePlace.LIST))
        failed.update(wish(BotFaceState.FAILED, 34f, BotFacePlace.LIST))
        assertEquals("failed", engines.moving.single().seed)
        start(failed)
        repeat(4) { tick(16_666_667) }
        engines.moving.single().restMs = 3_600_000.0
        repeat(4) { tick(16_666_667) }
        assertEquals("row", engines.moving.single().seed)
        assertTrue("the head stays down", failed.hasShaken)

        // Coming back on screen is not a new failure.
        row.leave()
        failed.update(wish(BotFaceState.FAILED, 34f, BotFacePlace.LIST, canMove = false))
        failed.update(wish(BotFaceState.FAILED, 34f, BotFacePlace.LIST))
        assertTrue(engines.moving.isEmpty())
        failed.update(wish(BotFaceState.WORKING, 34f, BotFacePlace.LIST))
        assertFalse(failed.hasShaken)
        failed.update(wish(BotFaceState.FAILED, 34f, BotFacePlace.LIST))
        assertEquals("failed", engines.moving.single().seed)
    }
}
