package si.goat.mobile.features.bots.face

import androidx.compose.runtime.BroadcastFrameClock
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.currentTime
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

/** What a face that stops and comes back does with the shared Rust engine. Skipped in a build without the library. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class BotFaceSharedEngineTest {
    private var nanos = 0L
    private val screen = BroadcastFrameClock()
    private val frames = ArrayList<BotFaceFrame>()

    /** The shared engine, which also keeps its pictures in [frames]. */
    private inner class Watched(private val engine: BotFaceEngine) : BotFaceEngine by engine {
        override fun step(dtMs: Double) = engine.step(dtMs).also { step -> step.frame?.let(frames::add) }
    }

    private fun motion(seed: String) = BotFaceMotion(
        BotFaceLibrary.GOAT_RIG, seed, BotFaceArbiter(),
        open = { rig, id, sizeDp, state -> BotFaceLibrary.open(rig, id, sizeDp, state)?.let(::Watched) },
    ) { nanos }

    private fun wish(state: BotFaceState, canMove: Boolean = true) =
        BotFaceWish(state, 96f, BotFacePlace.HERO, sinceMs = null, canMove = canMove, failedAtMs = 5L.takeIf { state == BotFaceState.FAILED })

    /** Lets the face move for [ms] and returns its pictures. */
    private fun TestScope.watch(motion: BotFaceMotion, ms: Long): List<BotFaceFrame> {
        frames.clear()
        val clock = backgroundScope.launch(screen) { motion.run() }
        repeat((ms * 60 / 1_000).toInt()) {
            nanos += 16_666_667
            advanceTimeBy((nanos / 1_000_000 - currentTime).coerceAtLeast(0))
            runCurrent()
            screen.sendFrame(nanos)
            runCurrent()
        }
        clock.cancel()
        runCurrent()
        return frames.toList()
    }

    /** The eyes are away only while the back of the head shows. */
    private fun List<BotFaceFrame>.turnAround() = any { it.contours[BotFaceLayer.EYES.ordinal] == 0 }

    @Test fun aFaceThatJustTurnedDoesNotTurnAgainWhenItComesBack() = runTest {
        assumeTrue(BotFaceLibrary.isLinked)
        var turned = 0
        for (i in 0 until 60) {
            val motion = motion("bot $i")
            motion.update(wish(BotFaceState.WORKING))
            if (watch(motion, 2_000).turnAround()) {
                turned += 1
                motion.update(wish(BotFaceState.WORKING, canMove = false))
                nanos += 1_000_000_000
                motion.update(wish(BotFaceState.WORKING))
                assertTrue("bot $i turned again", !watch(motion, 8_000).turnAround())
            }
            motion.leave()
        }
        assertTrue("$turned of 60 turned at first", turned >= 10)
    }

    @Test fun aTouchDoesNotShakeAFailedHeadAgain() = runTest {
        assumeTrue(BotFaceLibrary.isLinked)
        val motion = motion("bot")
        motion.update(wish(BotFaceState.FAILED))
        assertTrue("it shakes once", watch(motion, 4_000).size > 30)
        assertTrue(motion.hasShaken)
        assertEquals(0, motion.turn)
        motion.dragStart()
        motion.dragEnd()
        assertTrue(motion.turn > 0)
        val after = watch(motion, 2_000)
        assertTrue("${after.size} pictures after a touch that moved nothing", after.size <= 2)
        motion.leave()
    }
}
