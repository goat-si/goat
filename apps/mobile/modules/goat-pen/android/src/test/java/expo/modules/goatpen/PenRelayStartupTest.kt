package expo.modules.goatpen

import android.app.Activity
import android.content.ContextWrapper
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.Future
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(manifest = Config.NONE)
class PenRelayStartupTest {
  /**
   * Expo builds the listener list inside MainActivity.<init>(), before Activity.attachBaseContext(): the activity is a
   * ContextWrapper whose base is still null, so any context call there threw a NullPointerException on every Android
   * launch (goat2-android-v0.1.0-beta.20261218.1).
   */
  @Test fun listenerListIsBuiltWithoutTouchingTheUnattachedActivity() {
    val unattached = object : ContextWrapper(null) {}
    val listeners = GoatPenStartupPackage().createReactActivityLifecycleListeners(unattached)
    assertEquals(1, listeners.size)
  }

  /** The attached activity's onCreate schedules the read once; recreation does not schedule again. */
  @Test fun attachedActivityOnCreateSchedulesTheReadOnce() {
    val loaded = CountDownLatch(1)
    val loads = AtomicInteger()
    val startup = PenRelayStartup {
      loads.incrementAndGet()
      loaded.countDown()
      "relay"
    }
    val listener = PenRelayPreloadListener(startup)
    val controller = Robolectric.buildActivity(Activity::class.java).create()
    try {
      listener.onCreate(controller.get(), null)
      assertTrue(loaded.await(10, TimeUnit.SECONDS))
      listener.onCreate(controller.get(), null)
      assertEquals(1, loads.get())
    } finally {
      controller.destroy()
    }
  }

  /** A build that links goat-pen-rs (manifest si.goat.pen.rs_linked) makes no Go call at launch (mobile Pen L1-E). */
  @Test fun preloadsGoRelaysOnlyWithoutTheRustLibrary() {
    assertTrue(shouldPreloadGoRelays(null))
    assertTrue(shouldPreloadGoRelays("false"))
    assertTrue(!shouldPreloadGoRelays("true"))
  }

  @Test fun activityRecreationDoesNotRescheduleOrMutateTheChannelList() {
    var reads = 0
    val startup = PenRelayStartup { reads++; "second\n\nfirst\n" }
    var work: (() -> Unit)? = null
    startup.schedule { work = it }
    assertNull(startup.peek())
    assertEquals(0, reads)
    work!!()
    startup.schedule { error("activity recreation scheduled a second load") }
    assertEquals(listOf("second", "first"), startup.peek())
    assertThrows(UnsupportedOperationException::class.java) {
      (startup.peek() as MutableList<String>).clear()
    }
    assertEquals(listOf("second", "first"), startup.read())
    assertEquals(1, reads)
  }

  @Test fun demandNeverJoinsASlowLaunchWorker() {
    val entered = CountDownLatch(1)
    val release = CountDownLatch(1)
    val reads = AtomicInteger()
    val startup = PenRelayStartup {
      if (reads.incrementAndGet() == 1) {
        entered.countDown()
        check(release.await(10, TimeUnit.SECONDS))
      }
      "relay"
    }
    val executor = Executors.newSingleThreadExecutor()
    try {
      lateinit var loading: Future<*>
      startup.schedule { work -> loading = executor.submit { work() } }
      assertTrue(entered.await(5, TimeUnit.SECONDS))
      assertNull(startup.peek())
      assertEquals(listOf("relay"), startup.read())
      assertEquals(listOf("relay"), startup.peek())
      release.countDown()
      loading.get(5, TimeUnit.SECONDS)
    } finally {
      release.countDown()
      executor.shutdown()
      assertTrue(executor.awaitTermination(5, TimeUnit.SECONDS))
    }
    assertEquals(2, reads.get())
  }

  @Test fun linkageIsAnExceptionOnBothPathsAndEmptyResultsStayUncached() {
    var attempts = 0
    val startup = PenRelayStartup {
      when (++attempts) {
        1 -> throw UnsatisfiedLinkError()
        2 -> throw NoClassDefFoundError()
        3 -> ""
        else -> "relay"
      }
    }
    startup.schedule { work -> assertThrows(IllegalStateException::class.java) { work() } }
    assertNull(startup.peek())
    assertThrows(IllegalStateException::class.java) { startup.read() }
    assertEquals(emptyList<String>(), startup.read())
    assertNull(startup.peek())
    assertEquals(listOf("relay"), startup.read())
    assertEquals(listOf("relay"), startup.peek())
  }
}
