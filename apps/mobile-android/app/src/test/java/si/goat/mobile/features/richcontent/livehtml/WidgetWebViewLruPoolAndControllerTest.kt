package si.goat.mobile.features.richcontent.livehtml

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class WidgetWebViewLruPoolAndControllerTest {

    private class FakeTimerScheduler {
        private data class Entry(val id: Int, val runAtMs: Long, val task: () -> Unit, var cancelled: Boolean = false)

        private var nowMs: Long = 0L
        private var nextId: Int = 1
        private val entries = mutableListOf<Entry>()

        fun schedule(delayMs: Long, task: () -> Unit): () -> Unit {
            val entry = Entry(id = nextId++, runAtMs = nowMs + delayMs, task = task)
            entries.add(entry)
            return { entry.cancelled = true }
        }

        fun advanceBy(deltaMs: Long) {
            nowMs += deltaMs
            while (true) {
                val next = entries
                    .filter { !it.cancelled && it.runAtMs <= nowMs }
                    .minByOrNull { it.runAtMs } ?: break
                entries.remove(next)
                next.task()
            }
        }
    }

    @Test
    fun lruPoolEnforcesCapsMemoryWarningBackgroundAndHeightCache() {
        val pool = WidgetWebViewLruPool()
        assertEquals(MAX_ACTIVE_MOBILE_WEBVIEWS_NORMAL, pool.getCap())

        for (i in 1..10) {
            pool.updateSlot("w-$i", WidgetWebViewSlotRegistration(visible = true, streaming = i == 1, sizeVisible = 100f))
            assertTrue(pool.getActiveCount() <= 2)
        }
        assertEquals(listOf("w-1", "w-10"), pool.getActiveIds().sorted())

        val evictedWarning = pool.setMemoryWarning(true)
        assertEquals(MAX_ACTIVE_MOBILE_WEBVIEWS_MEMORY_WARNING, pool.getCap())
        assertEquals(1, evictedWarning)
        assertEquals(listOf("w-1"), pool.getActiveIds())

        val evictedBg = pool.setAppState("background")
        assertEquals(MAX_ACTIVE_MOBILE_WEBVIEWS_BACKGROUND, pool.getCap())
        assertEquals(1, evictedBg)
        assertEquals(0, pool.getActiveCount())

        pool.stepForegroundRestore(1)
        assertEquals(1, pool.getActiveCount())

        pool.setAppState("active")
        assertEquals(1, pool.getActiveCount())

        pool.setMemoryWarning(false)
        assertEquals(2, pool.getActiveCount())

        pool.setCachedHeight("w-10", 342)
        pool.updateSlot("w-10", WidgetWebViewSlotRegistration(visible = false, streaming = false, sizeVisible = 0f))
        assertFalse(pool.isActive("w-10"))
        assertEquals(342, pool.getCachedHeight("w-10"))

        // Tapping restore placeholder activates an evicted visible slot immediately.
        assertFalse(pool.isActive("w-2"))
        assertTrue(pool.touchSlot("w-2"))
        assertTrue(pool.isActive("w-2"))
    }

    @Test
    fun lruPoolDebouncesNonStreamingHydrationBy120Ms() {
        val scheduler = FakeTimerScheduler()
        val pool = WidgetWebViewLruPool(scheduleTimer = scheduler::schedule)

        pool.updateSlot("m-fling", WidgetWebViewSlotRegistration(visible = false, streaming = false, sizeVisible = 0f))
        assertFalse(pool.isActive("m-fling"))

        // Enters viewport during fast fling then leaves after 50ms -> never hydrates
        pool.updateSlot(
            "m-fling",
            WidgetWebViewSlotRegistration(visible = true, streaming = false, sizeVisible = 1f),
            debounceHydrationMs = MOBILE_WIDGET_HYDRATION_DEBOUNCE_MS,
        )
        scheduler.advanceBy(50L)
        assertFalse(pool.isActive("m-fling"))
        pool.updateSlot(
            "m-fling",
            WidgetWebViewSlotRegistration(visible = false, streaming = false, sizeVisible = 0f),
            debounceHydrationMs = MOBILE_WIDGET_HYDRATION_DEBOUNCE_MS,
        )
        scheduler.advanceBy(MOBILE_WIDGET_HYDRATION_DEBOUNCE_MS)
        assertFalse(pool.isActive("m-fling"))

        // Settles in viewport for >= 120ms -> hydrates cleanly
        pool.updateSlot(
            "m-fling",
            WidgetWebViewSlotRegistration(visible = true, streaming = false, sizeVisible = 2f),
            debounceHydrationMs = MOBILE_WIDGET_HYDRATION_DEBOUNCE_MS,
        )
        scheduler.advanceBy(MOBILE_WIDGET_HYDRATION_DEBOUNCE_MS)
        assertTrue(pool.isActive("m-fling"))
    }

    @Test
    fun quantizesVisibilityBucketsCleanly() {
        assertEquals(0, quantizeMobileWidgetVisibilityBucket(0f, 300f))
        assertEquals(0, quantizeMobileWidgetVisibilityBucket(-12f, 300f))
        assertEquals(1, quantizeMobileWidgetVisibilityBucket(1f, 300f))
        assertEquals(1, quantizeMobileWidgetVisibilityBucket(149f, 300f))
        assertEquals(2, quantizeMobileWidgetVisibilityBucket(150f, 300f))
        assertEquals(2, quantizeMobileWidgetVisibilityBucket(300f, 300f))
        assertEquals(1, quantizeMobileWidgetVisibilityBucket(40f))
        assertEquals(2, quantizeMobileWidgetVisibilityBucket(120f))
    }

    @Test
    fun controllerThrottlesStreamingPatchesFlushesFinalImmediatelyAndInjectsChartRuntimeOnce() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val scope = TestScope(dispatcher)
        val injected = mutableListOf<String>()
        val controller = LiveVisualPatchController(
            scope = scope,
            nowMs = { testScheduler.currentTime },
            chartRuntimeLoader = { "window.GoatViz={};window.Chart=function(){};" },
            onEvaluateScript = { injected.add(it) },
            processTerminatedMessage = "Visual process terminated repeatedly.",
        )

        val chartHtml =
            """<script src="https://cdn.jsdelivr.net/npm/chart.js@4.4.0/dist/chart.umd.min.js"></script><canvas id="c"></canvas><script>new Chart(c,{})</script>"""

        controller.updateContent(html = "<div>chunk 1</div>", isFinal = false)
        assertEquals(0, injected.size) // Shell not loaded yet

        controller.onShellLoaded(themeScript = "theme();", visibilityScript = "vis(true);")
        assertTrue(injected.any { it.contains("theme();") })
        assertTrue(injected.any { it.contains("chunk 1") })
        val countAfterLoad = injected.size

        // Rapid updates within 135ms coalesce
        controller.updateContent(html = "<div>chunk 2</div>", isFinal = false)
        controller.updateContent(html = "<div>chunk 3</div>", isFinal = false)
        assertEquals(countAfterLoad, injected.size)

        scope.advanceTimeBy(LIVE_VISUAL_PATCH_THROTTLE_MS + 5)
        scope.runCurrent()
        assertEquals(countAfterLoad + 1, injected.size)
        assertTrue(injected.last().contains("chunk 3"))
        assertTrue(injected.last().contains(""""isFinal":false"""))
        assertFalse(injected.last().contains(""""runtimeJs""""))

        // Final chart chunk flushes immediately, strips CDN script, injects runtime once
        controller.updateContent(html = chartHtml, isFinal = true)
        assertTrue(injected.last().contains(""""isFinal":true"""))
        assertTrue(injected.last().contains(""""runtimeJs""""))
        assertFalse(injected.last().contains("cdn.jsdelivr.net/npm/chart.js"))

        // Second final update in same generation does NOT re-inject runtimeJs
        controller.updateContent(html = "$chartHtml<!--2-->", isFinal = true)
        assertFalse(injected.last().contains(""""runtimeJs""""))

        // Crash recovery bumps generation (up to 3) and re-injects runtimeJs on reload
        val crashError1 = controller.onRenderProcessGone()
        assertNull(crashError1)
        assertEquals(1, controller.generation)
        controller.onShellLoaded(themeScript = "theme();", visibilityScript = "vis(true);")
        assertTrue(injected.last().contains(""""runtimeJs""""))

        assertNull(controller.onRenderProcessGone()) // crash 2
        assertNull(controller.onRenderProcessGone()) // crash 3
        val crashError4 = controller.onRenderProcessGone() // crash 4 -> gives up
        assertNotNull(crashError4)
        assertEquals(LiveVisualErrorKind.RUNTIME, crashError4?.kind)
        assertEquals("Visual process terminated repeatedly.", crashError4?.message)
    }

    @Test
    fun heightControllerDebouncesStreamingAndSnapsOnFinalAndResetsOnCellRecycle() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val scope = TestScope(dispatcher)
        val pool = WidgetWebViewLruPool()
        val committed = mutableListOf<Int>()
        val heightController = LiveVisualHeightController(
            id = "viz-1",
            pool = pool,
            scope = scope,
            onHeightCommitted = { committed.add(it) },
        )
        assertEquals(LIVE_VISUAL_DEFAULT_HEIGHT, heightController.currentHeight)

        // Streaming height change is debounced by 250ms
        heightController.onMeasuredHeight(measuredHeight = 400.0, isFinal = false)
        assertEquals(LIVE_VISUAL_DEFAULT_HEIGHT, heightController.currentHeight)

        scope.advanceTimeBy(100L)
        scope.runCurrent()
        assertEquals(LIVE_VISUAL_DEFAULT_HEIGHT, heightController.currentHeight)

        scope.advanceTimeBy(LIVE_VISUAL_HEIGHT_DEBOUNCE_MS)
        scope.runCurrent()
        assertEquals(448, heightController.currentHeight) // ceil(400/64)*64 = 448
        assertEquals(448, pool.getCachedHeight("viz-1"))

        // Final height cancels debounce and snaps immediately to exact height
        heightController.onMeasuredHeight(measuredHeight = 600.0, isFinal = false)
        heightController.onMeasuredHeight(measuredHeight = 312.0, isFinal = true)
        assertEquals(312, heightController.currentHeight)
        assertEquals(312, pool.getCachedHeight("viz-1"))

        // Rebind to new cell id resets height cleanly (using cached height if present, else default)
        pool.setCachedHeight("viz-2", 520)
        heightController.rebind("viz-2")
        assertEquals(520, heightController.currentHeight)

        heightController.rebind("viz-3")
        assertEquals(LIVE_VISUAL_DEFAULT_HEIGHT, heightController.currentHeight)
    }
}
