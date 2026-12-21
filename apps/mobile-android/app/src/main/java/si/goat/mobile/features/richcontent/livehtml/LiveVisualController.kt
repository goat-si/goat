package si.goat.mobile.features.richcontent.livehtml

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/**
 * Coroutine-driven streaming patch throttler (135 ms), lazy offline chart runtime injector,
 * and render-process crash recovery state machine (up to 3 recoveries).
 * Mirrors `apps/mobile/src/features/threads/LiveVisualWebView.tsx:LiveVisualWebViewSurface`.
 */
internal class LiveVisualPatchController(
    private val scope: CoroutineScope,
    private val nowMs: () -> Long = System::currentTimeMillis,
    private val chartRuntimeLoader: () -> String? = { null },
    private val processTerminatedMessage: String = "",
    private val maxBytes: Int = WIDGET_STREAM_MAX_BYTES,
    private val onEvaluateScript: (String) -> Unit,
) {
    var generation: Int = 0
        private set

    var shellLoaded: Boolean = false
        private set

    private var seq: Int = 0
    private var hasInjectedPatch: Boolean = false
    private var lastInjectedAtMs: Long = 0L
    private var crashCount: Int = 0
    private var runtimeInjectedGeneration: Int = -1
    private var lastInjectedThemeScript: String = ""
    private var lastFlushedHtml: String? = null
    private var lastFlushedIsFinal: Boolean = false
    private var lastFlushedGeneration: Int = -1
    private var latestHtml: String = ""
    private var latestIsFinal: Boolean = false
    private var throttleJob: Job? = null

    fun updateContent(html: String, isFinal: Boolean) {
        if (shellLoaded &&
            lastFlushedGeneration == generation &&
            lastFlushedHtml == html &&
            lastFlushedIsFinal == isFinal &&
            throttleJob == null
        ) {
            return
        }
        latestHtml = html
        latestIsFinal = isFinal
        if (!shellLoaded) return
        if (isFinal) {
            flushPatchNow()
            return
        }
        val elapsed = nowMs() - lastInjectedAtMs
        if (!hasInjectedPatch || elapsed >= LIVE_VISUAL_PATCH_THROTTLE_MS) {
            flushPatchNow()
            return
        }
        if (throttleJob == null) {
            val remaining = (LIVE_VISUAL_PATCH_THROTTLE_MS - elapsed).coerceAtLeast(1L)
            throttleJob = scope.launch {
                delay(remaining)
                throttleJob = null
                flushPatchNow()
            }
        }
    }

    fun onShellLoaded(themeScript: String, visibilityScript: String) {
        shellLoaded = true
        lastInjectedThemeScript = themeScript
        onEvaluateScript(themeScript)
        onEvaluateScript(visibilityScript)
        flushPatchNow()
    }

    fun updateThemeScript(themeScript: String) {
        if (!shellLoaded) return
        if (lastInjectedThemeScript == themeScript) return
        lastInjectedThemeScript = themeScript
        onEvaluateScript(themeScript)
    }

    fun updateVisibilityScript(visibilityScript: String) {
        if (!shellLoaded) return
        onEvaluateScript(visibilityScript)
    }

    /**
     * Handles `WebViewClient.onRenderProcessGone`. Returns `null` when recovery proceeds (bumps
     * [generation] for a zero-network shell remount), or a fatal [LiveVisualRuntimeError] once
     * [LIVE_VISUAL_MAX_CRASH_RECOVERIES] is exceeded.
     */
    fun onRenderProcessGone(): LiveVisualRuntimeError? {
        crashCount += 1
        if (crashCount > LIVE_VISUAL_MAX_CRASH_RECOVERIES) {
            return LiveVisualRuntimeError(
                kind = LiveVisualErrorKind.RUNTIME,
                message = processTerminatedMessage,
            )
        }
        throttleJob?.cancel()
        throttleJob = null
        shellLoaded = false
        lastInjectedThemeScript = ""
        lastFlushedHtml = null
        lastFlushedIsFinal = false
        lastFlushedGeneration = -1
        generation += 1
        return null
    }

    fun dispose() {
        throttleJob?.cancel()
        throttleJob = null
        shellLoaded = false
        lastFlushedHtml = null
        lastFlushedIsFinal = false
        lastFlushedGeneration = -1
    }

    private fun flushPatchNow() {
        throttleJob?.cancel()
        throttleJob = null
        if (!shellLoaded) return

        val rawHtml = latestHtml
        val isFinal = latestIsFinal
        if (lastFlushedGeneration == generation &&
            lastFlushedHtml == rawHtml &&
            lastFlushedIsFinal == isFinal
        ) {
            return
        }
        val needsChart = isFinal && needsChartRuntime(rawHtml)
        val html = if (needsChart) rewriteExternalChartScripts(rawHtml) else rawHtml
        val runtimeJs = if (needsChart && runtimeInjectedGeneration != generation) {
            chartRuntimeLoader()?.takeIf { it.isNotEmpty() }?.also {
                runtimeInjectedGeneration = generation
            }
        } else {
            null
        }

        seq += 1
        hasInjectedPatch = true
        lastInjectedAtMs = nowMs()
        lastFlushedHtml = rawHtml
        lastFlushedIsFinal = isFinal
        lastFlushedGeneration = generation
        onEvaluateScript(
            buildLiveVisualPatchScript(
                payload = LiveVisualPatchPayload(
                    html = html,
                    isFinal = isFinal,
                    seq = seq,
                    runtimeJs = runtimeJs,
                ),
                maxBytes = maxBytes,
            ),
        )
    }
}

/**
 * Debounces stepped streaming height changes by 250 ms while snapping immediately on `isFinal`,
 * caching heights in the LRU pool and resetting cleanly when recycled to a new visual id.
 * Mirrors `apps/mobile/src/features/threads/LiveVisualWebView.tsx:LiveVisualWebView`.
 */
internal class LiveVisualHeightController(
    id: String,
    private val pool: WidgetWebViewLruPool,
    private val scope: CoroutineScope,
    private val initialHeight: Int = LIVE_VISUAL_DEFAULT_HEIGHT,
    private val onHeightCommitted: (Int) -> Unit,
) {
    private var currentId: String = id
    private var debounceJob: Job? = null
    private var pendingHeight: Int? = null

    var currentHeight: Int = resolveInitialHeight(id, initialHeight)
        private set

    fun rebind(newId: String, newInitialHeight: Int = initialHeight) {
        if (currentId == newId) return
        currentId = newId
        debounceJob?.cancel()
        debounceJob = null
        pendingHeight = null
        currentHeight = resolveInitialHeight(newId, newInitialHeight)
        onHeightCommitted(currentHeight)
    }

    fun onReadyHeight(measuredHeight: Double, isFinal: Boolean) {
        if (!measuredHeight.isFinite() || measuredHeight <= 0.0) return
        val next = computeSteppedStreamHeight(currentHeight, measuredHeight, isFinal)
        val pending = pendingHeight
        if (isFinal || (pending != null && pending <= next)) {
            debounceJob?.cancel()
            debounceJob = null
            pendingHeight = null
        }
        if (next != currentHeight) {
            commitHeight(next)
        }
    }

    fun onMeasuredHeight(measuredHeight: Double, isFinal: Boolean) {
        if (isFinal) {
            debounceJob?.cancel()
            debounceJob = null
            pendingHeight = null
            val exact = computeSteppedStreamHeight(currentHeight, measuredHeight, isFinal = true)
            if (exact != currentHeight || pool.getCachedHeight(currentId) != exact) {
                commitHeight(exact)
            }
            return
        }
        val stepped = computeSteppedStreamHeight(currentHeight, measuredHeight, isFinal = false)
        if (stepped == currentHeight) return
        pendingHeight = maxOf(pendingHeight ?: stepped, stepped)
        if (debounceJob == null) {
            debounceJob = scope.launch {
                delay(LIVE_VISUAL_HEIGHT_DEBOUNCE_MS)
                debounceJob = null
                val pending = pendingHeight
                pendingHeight = null
                if (pending != null && pending > currentHeight) {
                    commitHeight(pending)
                }
            }
        }
    }

    fun dispose() {
        debounceJob?.cancel()
        debounceJob = null
        pendingHeight = null
    }

    private fun commitHeight(nextHeight: Int) {
        currentHeight = nextHeight
        pool.setCachedHeight(currentId, nextHeight)
        if (pool !== mobileWidgetWebViewLru) {
            setCachedWidgetHeight(currentId, nextHeight)
        }
        onHeightCommitted(nextHeight)
    }

    private fun resolveInitialHeight(targetId: String, fallbackHeight: Int): Int =
        pool.getCachedHeight(targetId)
            ?: getCachedWidgetHeight(targetId)
            ?: clampLiveVisualHeight(fallbackHeight)
}
