package ai.trygoat.bridge.access

import android.content.Context
import android.os.Looper
import android.os.SystemClock
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup
import android.view.WindowManager
import android.widget.TextView
import ai.trygoat.bridge.BridgeApplication
import ai.trygoat.bridge.MemoryControlStore
import ai.trygoat.bridge.SCREEN
import ai.trygoat.bridge.control.BridgeControlState
import ai.trygoat.bridge.control.Origin
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.shadow.api.Shadow
import org.robolectric.shadows.ShadowWindowManagerImpl
import java.util.concurrent.TimeUnit

/** The cover of a return to the home screen, in the window manager of Robolectric. */
@RunWith(RobolectricTestRunner::class)
@Config(application = BridgeApplication::class, qualifiers = "w411dp-h891dp-420dpi")
class HeldCoverTest {
    private val service = Robolectric.buildService(DeviceControlAccessibilityService::class.java).create().get()
    private val control = BridgeControlState(MemoryControlStore())
    private val main = CoroutineScope(Dispatchers.Main.immediate)
    private val kept = ArrayList<Boolean>()
    private val chosen = ArrayList<Boolean>()
    private val manager = service.getSystemService(Context.WINDOW_SERVICE) as WindowManager
    private val views: List<View> get() = Shadow.extract<ShadowWindowManagerImpl>(manager).views
    private val pill: ViewGroup get() = views.filterIsInstance<ViewGroup>().single()

    private fun overlay(held: Boolean = false) =
        AgentPresenceOverlay(service, control, main, onCovered = { chosen += it }, held = held, onHeld = { kept += it }) { SCREEN }

    private fun AgentPresenceOverlay.hold(value: Boolean) {
        val done = main.launch { holdCover(value) }
        shadowOf(Looper.getMainLooper()).idleFor(1, TimeUnit.SECONDS)
        assertTrue(done.isCompleted)
    }

    private fun show() = (0 until pill.childCount).map { pill.getChildAt(it) as TextView }.single { it.text.toString() == "Show screen" }

    @Test
    fun itCoversWithoutBecomingAChoiceOfThePerson() {
        val overlay = overlay()
        overlay.setConnected(true)
        overlay.hold(true)
        assertTrue(overlay.isScreenCovered)
        overlay.setConnected(false)
        control.revoke(Origin.HOST)
        assertTrue("neither a lost connection nor the host lifts it", overlay.isScreenCovered)
        overlay.hold(false)
        assertTrue(views.isEmpty())
        assertEquals(listOf(true, false), kept)
        assertTrue(chosen.isEmpty())
    }

    @Test
    fun itComesBackAfterARestartAndShowScreenEndsIt() {
        val overlay = overlay(held = true)
        assertTrue(overlay.isScreenCovered)
        assertEquals(View.VISIBLE, show().visibility)
        show().performClick()
        assertTrue(views.isEmpty())
        assertEquals(listOf(false), kept)
    }

    @Test
    fun aCoverWithoutAFrameIsNotConfirmedAndStays() {
        val overlay = overlay()
        var drawn: Boolean? = null
        main.launch { drawn = overlay.holdCover(true) }
        // Robolectric draws nothing by itself.
        shadowOf(Looper.getMainLooper()).idleFor(1, TimeUnit.SECONDS)
        assertEquals(false, drawn)
        assertTrue(overlay.isScreenCovered)
    }

    @Test
    fun theBlackScreenOfThePersonOutlivesIt() {
        val overlay = overlay()
        overlay.setCovered(true)
        overlay.hold(true)
        overlay.hold(false)
        assertTrue(overlay.isScreenCovered)
    }

    @Test
    fun aTouchAnywhereEndsTheCountdown() {
        val overlay = overlay()
        overlay.setConnected(true)
        val params = pill.layoutParams as WindowManager.LayoutParams
        assertTrue(params.flags and WindowManager.LayoutParams.FLAG_WATCH_OUTSIDE_TOUCH != 0)
        fun work() = runBlocking { control.use.work { control.use.gesture(control.touchFence(0)) { true } } }
        fun touch(at: Long) = pill.dispatchTouchEvent(MotionEvent.obtain(at, at, MotionEvent.ACTION_OUTSIDE, 0f, 0f, 0))
        work()
        touch(SystemClock.uptimeMillis())
        assertNotNull("the touch of the host itself", control.use.msUntilIdle())
        shadowOf(Looper.getMainLooper()).idleFor(1, TimeUnit.SECONDS)
        touch(SystemClock.uptimeMillis())
        assertNull(control.use.msUntilIdle())
        work()
        shadowOf(Looper.getMainLooper()).idleFor(1, TimeUnit.SECONDS)
        overlay.setOwnScreenVisible(true)
        assertNull("this app is in front", control.use.msUntilIdle())
    }
}
