package expo.modules.goatnativecontrols

import android.os.Looper
import android.view.WindowManager
import androidx.activity.ComponentActivity
import java.time.Duration
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config

// Robolectric runs animation frames and the real activity lifecycle but never draws a window, so
// the draw is injected: `draws` holds what runs once the window has drawn the masked views.
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [36], manifest = Config.NONE)
class SecureWindowFlagTest {
  private val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
  private val activity = controller.get()
  private val draws = mutableListOf<Runnable>()
  private val flag = SecureWindowFlag(afterNextDraw = { _, run -> draws += run })

  private fun secure(): Boolean =
    activity.window.attributes.flags and WindowManager.LayoutParams.FLAG_SECURE != 0

  private fun idleFrames() = shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(100))

  @Test
  fun clearWaitsUntilTheWindowHasDrawnTheMaskedValue() {
    flag.set(activity)
    flag.clearAfterMaskedFrame(activity)
    // Asked to clear right after React committed the masked value: it is not mounted or drawn yet.
    assertTrue(secure())
    idleFrames()
    assertTrue(secure())
    assertEquals(1, draws.size)
    draws.single().run()
    assertFalse(secure())
  }

  @Test
  fun aPausedActivityKeepsTheFlagUntilItResumesAndDraws() {
    flag.set(activity)
    // Backgrounded, or paused under a translucent activity while still drawing: React Native does
    // not mount the masked commit, so no draw may clear the flag.
    controller.pause()
    flag.clearAfterMaskedFrame(activity)
    idleFrames()
    assertEquals(0, draws.size)
    assertTrue(secure())
    controller.resume()
    flag.onResumed(activity)
    idleFrames()
    assertTrue(secure())
    assertEquals(1, draws.size)
    draws.single().run()
    assertFalse(secure())
  }

  @Test
  fun aPauseAfterTheDrawWaitStartedDefersTheClear() {
    flag.set(activity)
    flag.clearAfterMaskedFrame(activity)
    idleFrames()
    controller.pause()
    draws.removeAt(0).run()
    assertTrue(secure())
    controller.resume()
    flag.onResumed(activity)
    idleFrames()
    draws.single().run()
    assertFalse(secure())
  }

  @Test
  fun aNewRevealCancelsAPendingClear() {
    flag.set(activity)
    flag.clearAfterMaskedFrame(activity)
    idleFrames()
    flag.set(activity)
    draws.forEach(Runnable::run)
    flag.onResumed(activity)
    idleFrames()
    assertEquals(1, draws.size)
    assertTrue(secure())
  }

  @Test
  fun onlyTheLatestClearTakesEffect() {
    flag.set(activity)
    flag.clearAfterMaskedFrame(activity)
    flag.set(activity)
    flag.clearAfterMaskedFrame(activity)
    idleFrames()
    assertEquals(1, draws.size)
    draws.single().run()
    assertFalse(secure())
  }
}
