package ai.trygoat.bridge.access

import android.content.Context
import android.os.Looper
import android.view.View
import android.view.ViewGroup
import android.view.WindowManager
import android.widget.TextView
import ai.trygoat.bridge.BridgeApplication
import ai.trygoat.bridge.MemoryControlStore
import ai.trygoat.bridge.SCREEN
import ai.trygoat.bridge.control.BridgeControlState
import ai.trygoat.bridge.control.PausedBy
import ai.trygoat.bridge.rpc.BridgeException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowWindowManagerImpl
import org.robolectric.shadow.api.Shadow
import java.util.concurrent.TimeUnit

/** The real overlay in the window manager of Robolectric. */
@RunWith(RobolectricTestRunner::class)
@Config(application = BridgeApplication::class, qualifiers = "w411dp-h891dp-420dpi")
class AgentPresenceOverlayTest {
    private val service = Robolectric.buildService(DeviceControlAccessibilityService::class.java).create().get()
    private val control = BridgeControlState(MemoryControlStore())
    private val overlay = AgentPresenceOverlay(service, control, CoroutineScope(Dispatchers.Main.immediate)) { SCREEN }
    private val manager = service.getSystemService(Context.WINDOW_SERVICE) as WindowManager
    private val views: List<View> get() = Shadow.extract<ShadowWindowManagerImpl>(manager).views
    private val pill: ViewGroup get() = views.filterIsInstance<ViewGroup>().single()

    private fun button(text: String) =
        (0 until pill.childCount).map { pill.getChildAt(it) as TextView }.single { it.text.toString() == text }

    @Test
    fun theButtonsStopTheHostAndTheOverlayFollowsTheLink() {
        assertTrue(views.isEmpty())
        overlay.setConnected(true)
        assertEquals(2, views.size)
        overlay.setOwnScreenVisible(true)
        assertTrue(views.isEmpty())
        overlay.setOwnScreenVisible(false)
        assertEquals(2, views.size)
        button("Pause").performClick()
        assertEquals(PausedBy.PERSON, control.snapshot().pausedBy)
        button("Resume").performClick()
        assertFalse(control.snapshot().paused)
        button("Revoke all").performClick()
        assertTrue(control.snapshot().revoked)
        assertTrue(views.isEmpty())
    }

    @Test
    fun thePillAlwaysTakesTouchesAndNoSwipeMayCoverIt() = runBlocking {
        overlay.setConnected(true)
        val middle = SCREEN.width / 2
        val height = SCREEN.height
        val refused = runCatching { overlay.keepClear(TouchPath(middle, 5, middle, height - 5)) }.exceptionOrNull()
        assertTrue(refused is BridgeException)
        overlay.keepClear(TouchPath(middle, height / 2, middle, height - 5))
        val params = pill.layoutParams as WindowManager.LayoutParams
        assertEquals(0, params.flags and WindowManager.LayoutParams.FLAG_NOT_TOUCHABLE)
        assertEquals(WindowManager.LayoutParams.TYPE_ACCESSIBILITY_OVERLAY, params.type)
    }

    @Test
    fun aScreenshotSeesNoOverlayAndADetachedOneIsGone() {
        overlay.setConnected(true)
        val hiding = CoroutineScope(Dispatchers.Main.immediate).launch { overlay.suppressForScreenshot(true) }
        assertTrue("nothing may be captured before the empty frame is out", hiding.isActive)
        assertTrue(views.all { it.alpha == 0f })
        val accelerated = WindowManager.LayoutParams.FLAG_HARDWARE_ACCELERATED
        assertTrue(views.all { (it.layoutParams as WindowManager.LayoutParams).flags and accelerated != 0 })
        shadowOf(Looper.getMainLooper()).idleFor(1, TimeUnit.SECONDS)
        assertTrue(hiding.isCompleted)
        runBlocking { overlay.suppressForScreenshot(false) }
        assertTrue(views.all { it.alpha == 1f })
        overlay.detach()
        assertTrue(views.isEmpty())
    }
}
