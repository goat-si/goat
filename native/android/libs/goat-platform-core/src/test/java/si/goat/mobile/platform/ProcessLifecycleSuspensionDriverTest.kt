package si.goat.mobile.platform

import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.LifecycleRegistry
import org.junit.Assert.assertEquals
import org.junit.Test
import java.util.concurrent.Executor

class ProcessLifecycleSuspensionDriverTest {
  private class FakeOwner : LifecycleOwner {
    val registry = LifecycleRegistry.createUnsafe(this)
    override val lifecycle: Lifecycle get() = registry
  }

  @Test
  fun quiescesOnlyOnStopAndNotOnPauseForSplitScreenSafety() {
    val direct = Executor { it.run() }
    val suspension = NativeSuspension(executor = direct)
    val events = mutableListOf<String>()
    suspension.register(
      object : SuspensionParticipant {
        override fun willResignActive() { events += "willResignActive" }
        override fun didEnterBackground() { events += "didEnterBackground" }
        override fun willEnterForeground() { events += "willEnterForeground" }
        override fun didBecomeActive() { events += "didBecomeActive" }
        override val isQuiescent: Boolean get() = true
      },
    )

    val owner = FakeOwner()
    val driver = ProcessLifecycleSuspensionDriver(
      suspension = suspension,
      lifecycleProvider = { owner.lifecycle },
      mainPost = { it.run() },
    )
    driver.start()

    owner.registry.handleLifecycleEvent(Lifecycle.Event.ON_CREATE)
    owner.registry.handleLifecycleEvent(Lifecycle.Event.ON_START)
    owner.registry.handleLifecycleEvent(Lifecycle.Event.ON_RESUME)
    events.clear()

    // Split-Screen / DeX triggers ON_PAUSE without ON_STOP: must NOT enter background / quiesce cache.
    owner.registry.handleLifecycleEvent(Lifecycle.Event.ON_PAUSE)
    assertEquals(listOf("willResignActive"), events)
    assertEquals(AppLifecycleState.INACTIVE, suspension.currentState)

    // Real background transition triggers ON_STOP -> didEnterBackground.
    owner.registry.handleLifecycleEvent(Lifecycle.Event.ON_STOP)
    assertEquals(listOf("willResignActive", "didEnterBackground"), events)
    assertEquals(AppLifecycleState.BACKGROUND, suspension.currentState)

    // Returning to foreground.
    owner.registry.handleLifecycleEvent(Lifecycle.Event.ON_START)
    owner.registry.handleLifecycleEvent(Lifecycle.Event.ON_RESUME)
    assertEquals(
      listOf("willResignActive", "didEnterBackground", "willEnterForeground", "didBecomeActive"),
      events,
    )

    driver.stop()
    events.clear()
    owner.registry.handleLifecycleEvent(Lifecycle.Event.ON_PAUSE)
    assertEquals(emptyList<String>(), events)
  }
}
