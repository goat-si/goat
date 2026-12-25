package si.goat.mobile.features.bots.face

import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.RectF
import android.os.Looper
import android.os.SystemClock
import android.provider.Settings
import android.view.MotionEvent
import androidx.activity.ComponentActivity
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.LifecycleRegistry
import androidx.lifecycle.compose.LocalLifecycleOwner
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/** A moving face on a screen: what draws, what recomposes, what stops it, and who gets a touch. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w400dp-h800dp-mdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class BotFaceComposeTest {
    private val engines = FakeBotFaceEngines()
    private val arbiter = BotFaceArbiter()
    private var nanos = 1_000_000_000L
    private val motion = BotFaceMotion("goat", "bot", arbiter, engines::open, engines::rule) { nanos }
    private val still = BotFacePicture().apply { load(faceFrame()) }
    private val paint = BotFacePaint(BotFaceLook("goat", null, Color.Black, Color.White, isDark = false), 96f, RectF(3f, 3f, 21f, 20f))
    private var drawings = 0

    private val clock = BroadcastFrameClock()
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined + clock)
    private val recomposer = Recomposer(scope.coroutineContext)
    private val controller = Robolectric.buildActivity(ComponentActivity::class.java)
    private lateinit var view: ComposeView

    private fun show(content: @Composable () -> Unit) {
        controller.setup()
        scope.launch { recomposer.runRecomposeAndApplyChanges() }
        view = ComposeView(controller.get()).apply {
            setParentCompositionContext(recomposer)
            setContent(content)
        }
        controller.get().setContentView(view)
        frames(3)
    }

    @After fun close() {
        scope.cancel()
        if (::view.isInitialized) controller.pause().stop().destroy()
    }

    private fun frames(count: Int) = repeat(count) {
        nanos += 16_666_667
        Snapshot.sendApplyNotifications()
        shadowOf(Looper.getMainLooper()).idle()
        clock.sendFrame(nanos)
        shadowOf(Looper.getMainLooper()).idle()
        view.draw(Canvas(Bitmap.createBitmap(400, 800, Bitmap.Config.ARGB_8888)))
    }

    @Composable
    private fun Face(place: BotFacePlace = BotFacePlace.HERO, state: BotFaceState = BotFaceState.IDLE) =
        MovingFace(motion, still, paint, state, 96.dp, place, overlay = { drawings += 1 })

    private fun touch(action: Int, x: Float, y: Float) {
        val now = SystemClock.uptimeMillis()
        MotionEvent.obtain(now, now, action, x, y, 0).also { view.dispatchTouchEvent(it); it.recycle() }
        frames(1)
    }

    private fun swipe(dx: Float, dy: Float) {
        touch(MotionEvent.ACTION_DOWN, 48f, 48f)
        for (step in 1..6) touch(MotionEvent.ACTION_MOVE, 48f + dx * step / 6, 48f + dy * step / 6)
        touch(MotionEvent.ACTION_UP, 48f + dx, 48f + dy)
    }

    @Test fun aFrameDrawsAndNeverRecomposes() {
        show { Face() }
        val pictures = motion.pictures
        val drawn = drawings
        val changes = recomposer.changeCount
        frames(60)
        assertEquals(60, motion.pictures - pictures)
        // The window and this test both draw the screen.
        assertTrue("${drawings - drawn} drawings", drawings - drawn >= 60)
        assertEquals("recompositions", changes, recomposer.changeCount)

        // The counter does count: a state the face reads in its composition moves it.
        engines.moving.single()
        motion.leave()
        frames(2)
        assertTrue(recomposer.changeCount > changes)
    }

    @Test fun aRestingFaceDoesNotDraw() {
        show { Face() }
        engines.moving.single().restMs = 60_000.0
        frames(1)
        val pictures = motion.pictures
        frames(30)
        assertEquals(pictures, motion.pictures)
        assertFalse("a display frame is asked for", clock.hasAwaiters)
    }

    @Test fun aFaceStopsWhileItsTabIsHiddenOrTheAppIsInTheBackground() {
        val pane = object : LifecycleOwner {
            override val lifecycle = LifecycleRegistry(this)
        }
        pane.lifecycle.currentState = Lifecycle.State.RESUMED
        show { CompositionLocalProvider(LocalLifecycleOwner provides pane) { Face() } }
        assertEquals(1, engines.moving.size)
        pane.lifecycle.currentState = Lifecycle.State.CREATED
        frames(3)
        assertTrue(engines.moving.isEmpty())
        val pictures = motion.pictures
        frames(20)
        assertEquals(pictures, motion.pictures)
        pane.lifecycle.currentState = Lifecycle.State.RESUMED
        frames(3)
        assertEquals(1, engines.moving.size)
        assertEquals("frame", engines.moving.single().calls.first())
    }

    private fun drawing(): Bitmap = Bitmap.createBitmap(120, 120, Bitmap.Config.ARGB_8888).also { view.draw(Canvas(it)) }

    /** The engine of the test moves the head to the right for as long as it runs. */
    private fun assertStopsInTheStillPicture(stop: () -> Unit) {
        val atRest = drawing()
        frames(400)
        assertFalse("the face is in the middle of a move", drawing().sameAs(atRest))
        stop()
        frames(3)
        assertTrue(engines.moving.isEmpty())
        assertTrue("the still picture is back", drawing().sameAs(atRest))
    }

    @Test fun aFaceDoesNotFreezeInTheMiddleOfAMoveInTheBackground() {
        val pane = object : LifecycleOwner {
            override val lifecycle = LifecycleRegistry(this)
        }
        pane.lifecycle.currentState = Lifecycle.State.RESUMED
        show { CompositionLocalProvider(LocalLifecycleOwner provides pane) { Face(state = BotFaceState.WORKING) } }
        assertStopsInTheStillPicture { pane.lifecycle.currentState = Lifecycle.State.STARTED }
    }

    @Test fun aFaceDoesNotFreezeInTheMiddleOfAMoveWhenAnimationsAreSwitchedOff() {
        val resolver = androidx.test.core.app.ApplicationProvider.getApplicationContext<android.app.Application>().contentResolver
        show { Face(state = BotFaceState.WORKING) }
        assertStopsInTheStillPicture {
            Settings.Global.putFloat(resolver, Settings.Global.ANIMATOR_DURATION_SCALE, 0f)
            resolver.notifyChange(Settings.Global.getUriFor(Settings.Global.ANIMATOR_DURATION_SCALE), null)
        }
    }

    @Test fun aFaceThatScrollsAwayStops() {
        val scroll = ScrollState(0)
        show {
            Column(Modifier.fillMaxSize().verticalScroll(scroll)) {
                Face()
                Spacer(Modifier.height(2_000.dp))
            }
        }
        assertEquals(1, engines.moving.size)
        scope.launch { scroll.scrollTo(600) }
        frames(3)
        assertTrue(engines.moving.isEmpty())
        scope.launch { scroll.scrollTo(0) }
        frames(3)
        assertEquals(1, engines.moving.size)
    }

    @Test fun aFaceThatLeavesTheScreenClosesItsEngine() {
        var isShown by mutableStateOf(true)
        show { if (isShown) Face() }
        assertEquals(1, engines.moving.size)
        isShown = false
        frames(3)
        assertTrue(engines.moving.isEmpty())
        assertEquals(null, arbiter.owner)
    }

    @Test fun withoutAnimationsTheStillPictureShowsAndNoEngineOpens() {
        val resolver = androidx.test.core.app.ApplicationProvider.getApplicationContext<android.app.Application>().contentResolver
        Settings.Global.putFloat(resolver, Settings.Global.ANIMATOR_DURATION_SCALE, 0f)
        show { Face(state = BotFaceState.WORKING) }
        frames(10)
        assertTrue(engines.opened.isEmpty())
        val picture = Bitmap.createBitmap(400, 800, Bitmap.Config.ARGB_8888)
        view.draw(Canvas(picture))
        assertTrue("the head is drawn", android.graphics.Color.alpha(picture.getPixel(48, 70)) == 255)
        touch(MotionEvent.ACTION_DOWN, 48f, 48f)
        touch(MotionEvent.ACTION_UP, 48f, 48f)
        assertTrue(engines.opened.isEmpty())
    }

    @Test fun aSidewaysDragTurnsTheHeadAndAVerticalOneScrollsThePage() {
        val scroll = ScrollState(0)
        show {
            Column(Modifier.fillMaxSize().verticalScroll(scroll)) {
                Face()
                Spacer(Modifier.height(2_000.dp))
            }
        }
        val engine = engines.moving.single()
        swipe(dx = 6f, dy = -60f)
        assertTrue("the page scrolls", scroll.value > 0)
        assertFalse("dragStart" in engine.calls)
        scope.launch { scroll.scrollTo(0) }
        frames(3)

        val still = scroll.value
        swipe(dx = 80f, dy = 4f)
        assertEquals("the page holds still", still, scroll.value)
        val calls = engines.moving.single().calls
        assertTrue("dragStart" in calls && calls.last { it.startsWith("drag") } == "dragEnd")
        val turned = calls.filter { it.startsWith("dragBy") }.sumOf { it.split(" ")[1].toDouble() }
        assertTrue("$turned dp of 80", turned in 55.0..80.0)
    }

    @Test fun aFastSwipeThatIsMostlyVerticalScrollsThePage() {
        val scroll = ScrollState(0)
        show {
            Column(Modifier.fillMaxSize().verticalScroll(scroll)) {
                Face()
                Spacer(Modifier.height(2_000.dp))
            }
        }
        // The first move already passes the slop both ways.
        touch(MotionEvent.ACTION_DOWN, 48f, 60f)
        touch(MotionEvent.ACTION_MOVE, 72f, 10f)
        touch(MotionEvent.ACTION_MOVE, 80f, -40f)
        touch(MotionEvent.ACTION_UP, 80f, -40f)
        assertTrue("the page scrolls", scroll.value > 0)
        assertFalse("dragStart" in engines.moving.single().calls)
    }

    @Test fun aButtonAroundAFaceKeepsItsClick() {
        var clicks = 0
        show { Box(Modifier.clickable { clicks += 1 }) { Face(BotFacePlace.LIST) } }
        touch(MotionEvent.ACTION_DOWN, 48f, 48f)
        touch(MotionEvent.ACTION_UP, 48f, 48f)
        assertEquals(1, clicks)
        assertFalse("tap" in engines.moving.single().calls)
        swipe(dx = 80f, dy = 0f)
        assertEquals("a drag is no click", 1, clicks)
        assertTrue("dragStart" in engines.moving.single().calls)
    }

    @Test fun aTapPlaysWhereNothingElseAnswers() {
        show { Face(BotFacePlace.HERO) }
        touch(MotionEvent.ACTION_DOWN, 48f, 48f)
        touch(MotionEvent.ACTION_UP, 48f, 48f)
        assertEquals(1, engines.moving.single().calls.count { it == "tap" })
    }
}
