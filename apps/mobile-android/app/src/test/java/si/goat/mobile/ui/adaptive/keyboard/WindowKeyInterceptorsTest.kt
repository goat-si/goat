package si.goat.mobile.ui.adaptive.keyboard

import android.app.Activity
import android.view.KeyEvent
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.features.adaptive.keyboard.installWindowKeyInterceptor

/** Pass-4 P2 (review round 1): chord hosts of one window share one interceptor and leave the window as they found it. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class WindowKeyInterceptorsTest {
    private val k = KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_K)

    @Test
    fun hostsRemovedOutOfOrderRestoreTheOriginalCallback() {
        val window = Robolectric.buildActivity(Activity::class.java).setup().get().window
        val original = window.callback
        val outer = installWindowKeyInterceptor(window) { false }
        val inner = installWindowKeyInterceptor(window) { false }
        outer.remove()
        inner.remove()
        assertSame(original, window.callback)
    }

    @Test
    fun theFirstHostToHandleAKeyWinsAndALaterOneStillRunsAfterTheFirstLeaves() {
        val window = Robolectric.buildActivity(Activity::class.java).setup().get().window
        val calls = mutableListOf<String>()
        val outer = installWindowKeyInterceptor(window) { calls += "outer"; true }
        val inner = installWindowKeyInterceptor(window) { calls += "inner"; true }
        assertTrue(window.callback.dispatchKeyEvent(k))
        assertEquals(listOf("outer"), calls)
        outer.remove()
        assertTrue(window.callback.dispatchKeyEvent(k))
        assertEquals(listOf("outer", "inner"), calls)
        inner.remove()
        assertFalse(calls.size > 2)
    }
}
