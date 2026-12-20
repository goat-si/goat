package si.goat.mobile.lifecycle

import android.content.ComponentCallbacks2
import android.content.Context
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.LifecycleRegistry
import androidx.test.core.app.ApplicationProvider
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import java.util.concurrent.Executor
import si.goat.mobile.app.GoatAndroidLifecycleDriver
import si.goat.mobile.app.GoatLifecycleParticipant
import si.goat.mobile.app.GoatMemoryTrimParticipant
import si.goat.mobile.app.MemoryPressureLevel
import si.goat.mobile.app.ProcessAppState

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class GoatAndroidLifecycleDriverTest {

    private val directExecutor = Executor { it.run() }

    @Test
    fun quiescesSqliteOnStopNotOnPauseProtectingSplitScreenAndDex() {
        val owner = FakeLifecycleOwner()
        val driver = GoatAndroidLifecycleDriver(executor = directExecutor)
        val context = ApplicationProvider.getApplicationContext<Context>()
        driver.attach(context, owner)

        val events = mutableListOf<String>()
        val cacheParticipant = RecordingLifecycleParticipant(events)

        // Registered while process is still BACKGROUND -> immediate catch-up quiesce.
        assertTrue(driver.registerLifecycleParticipant(cacheParticipant))
        assertEquals(listOf("didEnterBackground"), events)
        assertEquals(ProcessAppState.BACKGROUND, driver.currentState)

        events.clear()
        owner.handleEvent(Lifecycle.Event.ON_START)
        owner.handleEvent(Lifecycle.Event.ON_RESUME)
        assertEquals(listOf("willEnterForeground", "didBecomeActive"), events)
        assertEquals(ProcessAppState.ACTIVE, driver.currentState)

        // Split-Screen / DeX triggers ON_PAUSE only: MUST NOT fire didEnterBackground (SQLite close).
        events.clear()
        owner.handleEvent(Lifecycle.Event.ON_PAUSE)
        assertEquals(listOf("willResignActive"), events)
        assertEquals(ProcessAppState.INACTIVE, driver.currentState)
        assertFalse(events.contains("didEnterBackground"))

        // True backgrounding triggers ON_STOP: fires SQLite WAL flush / quiesce.
        events.clear()
        owner.handleEvent(Lifecycle.Event.ON_STOP)
        assertEquals(listOf("didEnterBackground"), events)
        assertEquals(ProcessAppState.BACKGROUND, driver.currentState)

        driver.detach()
        assertFalse(driver.isAttached)
    }

    @Test
    fun routesUiHiddenToWebViewEvictionAndMemoryPressureToRustCacheTrim() {
        val driver = GoatAndroidLifecycleDriver(executor = directExecutor)
        val uiHiddenCount = mutableListOf<Unit>()
        val trims = mutableListOf<Pair<Int, MemoryPressureLevel>>()

        driver.registerMemoryParticipant(
            object : GoatMemoryTrimParticipant {
                override fun onUiHidden() {
                    uiHiddenCount.add(Unit)
                }

                override fun onTrimMemory(androidLevel: Int, severity: MemoryPressureLevel) {
                    trims.add(androidLevel to severity)
                }
            },
        )

        // UI_HIDDEN evicts WebViews/UI caches only, not a memory-pressure trim.
        driver.onTrimMemory(ComponentCallbacks2.TRIM_MEMORY_UI_HIDDEN)
        assertEquals(1, uiHiddenCount.size)
        assertTrue(trims.isEmpty())

        // RUNNING_MODERATE (< RUNNING_LOW) is ignored.
        driver.onTrimMemory(ComponentCallbacks2.TRIM_MEMORY_RUNNING_MODERATE)
        assertEquals(1, uiHiddenCount.size)
        assertTrue(trims.isEmpty())

        // Genuine memory pressure levels map cleanly.
        driver.onTrimMemory(ComponentCallbacks2.TRIM_MEMORY_RUNNING_LOW)
        driver.onTrimMemory(ComponentCallbacks2.TRIM_MEMORY_MODERATE)
        driver.onTrimMemory(ComponentCallbacks2.TRIM_MEMORY_RUNNING_CRITICAL)
        driver.onLowMemory()

        assertEquals(
            listOf(
                ComponentCallbacks2.TRIM_MEMORY_RUNNING_LOW to MemoryPressureLevel.LOW,
                ComponentCallbacks2.TRIM_MEMORY_MODERATE to MemoryPressureLevel.MODERATE,
                ComponentCallbacks2.TRIM_MEMORY_RUNNING_CRITICAL to MemoryPressureLevel.CRITICAL,
                ComponentCallbacks2.TRIM_MEMORY_COMPLETE to MemoryPressureLevel.CRITICAL,
            ),
            trims,
        )
    }

    @Test
    fun isolatesThrowingParticipantSoOtherParticipantsStillQuiesce() {
        val reportedErrors = mutableListOf<String>()
        val driver = GoatAndroidLifecycleDriver(
            executor = directExecutor,
            errorReporter = { op, _ -> reportedErrors.add(op) },
        )
        val owner = FakeLifecycleOwner()
        val context = ApplicationProvider.getApplicationContext<Context>()
        driver.attach(context, owner)

        owner.handleEvent(Lifecycle.Event.ON_START)
        owner.handleEvent(Lifecycle.Event.ON_RESUME)

        val healthyEvents = mutableListOf<String>()
        val throwingParticipant = object : GoatLifecycleParticipant {
            override fun willResignActive() = Unit
            override fun didEnterBackground() = error("boom")
            override fun willEnterForeground() = Unit
            override fun didBecomeActive() = Unit
        }
        val healthyParticipant = RecordingLifecycleParticipant(healthyEvents)

        assertTrue(driver.registerLifecycleParticipant(throwingParticipant))
        assertTrue(driver.registerLifecycleParticipant(healthyParticipant))

        owner.handleEvent(Lifecycle.Event.ON_STOP)

        // LifecycleRegistry steps RESUMED -> STARTED (ON_PAUSE) -> CREATED (ON_STOP).
        assertEquals(listOf("willResignActive", "didEnterBackground"), healthyEvents)
        assertEquals(listOf("didEnterBackground"), reportedErrors)
        driver.detach()
    }

    @Test
    fun classifyMemoryPressureMatchesContract() {
        assertNull(GoatAndroidLifecycleDriver.classifyMemoryPressure(ComponentCallbacks2.TRIM_MEMORY_UI_HIDDEN))
        assertNull(GoatAndroidLifecycleDriver.classifyMemoryPressure(ComponentCallbacks2.TRIM_MEMORY_RUNNING_MODERATE))
        assertEquals(
            MemoryPressureLevel.LOW,
            GoatAndroidLifecycleDriver.classifyMemoryPressure(ComponentCallbacks2.TRIM_MEMORY_RUNNING_LOW),
        )
        assertEquals(
            MemoryPressureLevel.MODERATE,
            GoatAndroidLifecycleDriver.classifyMemoryPressure(ComponentCallbacks2.TRIM_MEMORY_MODERATE),
        )
        assertEquals(
            MemoryPressureLevel.CRITICAL,
            GoatAndroidLifecycleDriver.classifyMemoryPressure(ComponentCallbacks2.TRIM_MEMORY_RUNNING_CRITICAL),
        )
        assertEquals(
            MemoryPressureLevel.CRITICAL,
            GoatAndroidLifecycleDriver.classifyMemoryPressure(ComponentCallbacks2.TRIM_MEMORY_COMPLETE),
        )
    }

    @Test
    fun skipsQueuedCallbacksAfterParticipantUnregisters() {
        val pendingTasks = ArrayDeque<Runnable>()
        val manualExecutor = Executor { pendingTasks.addLast(it) }
        val driver = GoatAndroidLifecycleDriver(executor = manualExecutor)
        val owner = FakeLifecycleOwner()
        val context = ApplicationProvider.getApplicationContext<Context>()
        driver.attach(context, owner)

        val lifecycleEvents = mutableListOf<String>()
        val lifecycleParticipant = RecordingLifecycleParticipant(lifecycleEvents)
        val memoryEvents = mutableListOf<String>()
        val memoryParticipant = object : GoatMemoryTrimParticipant {
            override fun onUiHidden() {
                memoryEvents.add("uiHidden")
            }

            override fun onTrimMemory(androidLevel: Int, severity: MemoryPressureLevel) {
                memoryEvents.add("trim:$severity")
            }
        }

        assertTrue(driver.registerLifecycleParticipant(lifecycleParticipant))
        assertTrue(driver.registerMemoryParticipant(memoryParticipant))

        owner.handleEvent(Lifecycle.Event.ON_START)
        driver.onTrimMemory(ComponentCallbacks2.TRIM_MEMORY_UI_HIDDEN)
        driver.onTrimMemory(ComponentCallbacks2.TRIM_MEMORY_RUNNING_CRITICAL)

        // Unregister BEFORE queued tasks drain: stale queued tasks MUST be skipped.
        assertTrue(driver.unregisterLifecycleParticipant(lifecycleParticipant))
        assertTrue(driver.unregisterMemoryParticipant(memoryParticipant))

        while (pendingTasks.isNotEmpty()) {
            pendingTasks.removeFirst().run()
        }

        assertTrue(lifecycleEvents.isEmpty())
        assertTrue(memoryEvents.isEmpty())
        driver.detach()
    }

    @Test
    fun registerUnregisterReregisterBeforeDrainDoesNotEmitDuplicateStop() {
        val pendingTasks = ArrayDeque<Runnable>()
        val manualExecutor = Executor { pendingTasks.addLast(it) }
        val driver = GoatAndroidLifecycleDriver(executor = manualExecutor)
        val events = mutableListOf<String>()
        val participant = RecordingLifecycleParticipant(events)

        // Driver starts in BACKGROUND -> first registration queues catchUp.didEnterBackground (token 1).
        assertTrue(driver.registerLifecycleParticipant(participant))
        assertTrue(driver.unregisterLifecycleParticipant(participant))
        // Re-registering before queue drains assigns token 2 -> stale token-1 catchUp must be skipped.
        assertTrue(driver.registerLifecycleParticipant(participant))

        while (pendingTasks.isNotEmpty()) {
            pendingTasks.removeFirst().run()
        }

        assertEquals(listOf("didEnterBackground"), events)
    }

    private class FakeLifecycleOwner : LifecycleOwner {
        private val registry = LifecycleRegistry(this)
        override val lifecycle: Lifecycle get() = registry
        fun handleEvent(event: Lifecycle.Event) {
            registry.handleLifecycleEvent(event)
        }
    }

    private class RecordingLifecycleParticipant(
        private val sink: MutableList<String>,
    ) : GoatLifecycleParticipant {
        override fun willResignActive() {
            sink.add("willResignActive")
        }

        override fun didEnterBackground() {
            sink.add("didEnterBackground")
        }

        override fun willEnterForeground() {
            sink.add("willEnterForeground")
        }

        override fun didBecomeActive() {
            sink.add("didBecomeActive")
        }
    }
}
