package si.goat.mobile.features.bots.face

import androidx.compose.runtime.BroadcastFrameClock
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

/** When the engine behind a bot face is opened, handed on and closed, and that a reconnect is no new failure. */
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
}
