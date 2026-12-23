package si.goat.mobile.features.bots.face

import android.graphics.Bitmap
import android.graphics.Canvas
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.ui.graphics.Color
import kotlin.math.abs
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
import org.robolectric.annotation.GraphicsMode

/** What a face that stops and comes back does with the shared Rust engine. Skipped in a build without the library. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
@GraphicsMode(GraphicsMode.Mode.NATIVE)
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

    private fun BotFacePicture.drawn(): Bitmap = Bitmap.createBitmap(192, 192, Bitmap.Config.ARGB_8888).also {
        val look = BotFaceLook(BotFaceLibrary.GOAT_RIG, null, Color.Black, Color.White, false)
        BotFacePaint(look, 96f, checkNotNull(BotFaceLibrary.rest(look.rig, BotFaceState.IDLE)).bounds()).draw(Canvas(it), this, 192f)
    }

    /** How many pixels are clearly different. */
    private fun Bitmap.differs(other: Bitmap): Int = (0 until width * height).count {
        val a = getPixel(it % width, it / width)
        val b = other.getPixel(it % width, it / width)
        listOf(24, 16, 8, 0).any { shift -> abs((a ushr shift and 255) - (b ushr shift and 255)) > 48 }
    }

    @Test fun aFailedFaceIsNotLeftInTheMiddleOfAMove() = runTest {
        assumeTrue(BotFaceLibrary.isLinked)
        val motion = motion("bot")
        motion.update(wish(BotFaceState.FAILED))
        watch(motion, 4_000)
        val settled = motion.picture.drawn()
        repeat(4) { motion.tap() }
        watch(motion, 500)
        assertTrue("it is in the middle of a move", motion.picture.drawn().differs(settled) > 500)
        motion.update(wish(BotFaceState.FAILED, canMove = false))
        assertTrue(motion.showsLastPicture)
        val left = motion.picture.drawn().differs(settled)
        assertTrue("$left pixels differ from the head at rest", left < 60)
        motion.leave()
    }
}
