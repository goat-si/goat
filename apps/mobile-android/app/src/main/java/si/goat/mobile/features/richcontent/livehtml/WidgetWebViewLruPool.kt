package si.goat.mobile.features.richcontent.livehtml

import android.os.Handler
import android.os.Looper
import androidx.compose.foundation.layout.Box
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.layout.boundsInRoot
import androidx.compose.ui.layout.findRootCoordinates
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.lifecycle.DefaultLifecycleObserver
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.ProcessLifecycleOwner
import androidx.lifecycle.compose.LocalLifecycleOwner
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.math.ceil
import kotlin.math.max
import kotlin.math.min

const val MAX_ACTIVE_MOBILE_WEBVIEWS_NORMAL: Int = 2
const val MAX_ACTIVE_MOBILE_WEBVIEWS_MEMORY_WARNING: Int = 1
const val MAX_ACTIVE_MOBILE_WEBVIEWS_BACKGROUND: Int = 0
const val MOBILE_WIDGET_HYDRATION_DEBOUNCE_MS: Long = 120L

private const val MAX_CACHED_WIDGET_HEIGHTS = 512

data class MobileWidgetVisibility(
    val visible: Boolean,
    val sizeVisible: Float,
)

/**
 * Quantizes raw per-pixel viewability measurements into 3 coarse buckets (`0` = offscreen,
 * `1` = partially visible, `2` = >=50% visible) so continuous thread scrolling never triggers
 * per-pixel recomposition or LRU thrashing. Mirrors RN `quantizeMobileWidgetVisibilityBucket`.
 */
fun quantizeMobileWidgetVisibilityBucket(
    sizeVisible: Float,
    itemSize: Float? = null,
): Int {
    if (!sizeVisible.isFinite() || sizeVisible <= 0f) return 0
    val halfThreshold = if (itemSize != null && itemSize.isFinite() && itemSize > 0f) {
        itemSize * 0.5f
    } else {
        120f
    }
    return if (sizeVisible >= halfThreshold) 2 else 1
}

/**
 * Provided by virtualized feed rows and thread/tab host containers. `null` means rendered outside
 * a virtualized feed (e.g. artifact viewer or standalone preview), where callers treat visibility as true.
 */
val LocalThreadWidgetVisibility = compositionLocalOf<MobileWidgetVisibility?> { null }

/**
 * Pure visibility policy combining host/tab/lifecycle state, optional parent [LocalThreadWidgetVisibility],
 * and quantized viewport visibility bucket (`0` = offscreen, `1` = partial, `2` = >=50% visible).
 */
fun computeThreadWidgetVisibility(
    hostVisible: Boolean,
    sizeVisiblePx: Float = 120f,
    itemSizePx: Float? = null,
    parent: MobileWidgetVisibility? = null,
): MobileWidgetVisibility {
    if (!hostVisible || parent?.visible == false) {
        return MobileWidgetVisibility(visible = false, sizeVisible = 0f)
    }
    val bucket = quantizeMobileWidgetVisibilityBucket(sizeVisiblePx, itemSizePx)
    return MobileWidgetVisibility(
        visible = bucket > 0,
        sizeVisible = bucket.toFloat(),
    )
}

/** Computes visible vertical overlap in pixels between `[itemTopPx, itemBottomPx]` and `[0, viewportHeightPx]`. */
fun computeViewportVisibleHeightPx(
    itemTopPx: Float,
    itemBottomPx: Float,
    viewportHeightPx: Float,
): Float {
    if (!itemTopPx.isFinite() || !itemBottomPx.isFinite() || !viewportHeightPx.isFinite() || viewportHeightPx <= 0f) {
        return 0f
    }
    val clippedTop = max(0f, itemTopPx)
    val clippedBottom = min(viewportHeightPx, itemBottomPx)
    return max(0f, clippedBottom - clippedTop)
}

/**
 * Provides [LocalThreadWidgetVisibility] from a thread/tab container's focus and lifecycle state.
 * Pauses all descendant [LiveVisualCard] and [ThreadMcpAppInline] WebViews whenever [hostVisible] is
 * false, any parent visibility scope is hidden, or the host [LifecycleOwner] drops below STARTED.
 */
@Composable
fun ProvideThreadWidgetVisibility(
    hostVisible: Boolean,
    content: @Composable () -> Unit,
) {
    val parent = LocalThreadWidgetVisibility.current
    val lifecycleOwner = LocalLifecycleOwner.current
    var lifecycleStarted by remember(lifecycleOwner) {
        mutableStateOf(lifecycleOwner.lifecycle.currentState.isAtLeast(Lifecycle.State.STARTED))
    }
    DisposableEffect(lifecycleOwner) {
        val observer = LifecycleEventObserver { owner, _ ->
            lifecycleStarted = owner.lifecycle.currentState.isAtLeast(Lifecycle.State.STARTED)
        }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose { lifecycleOwner.lifecycle.removeObserver(observer) }
    }
    val effectiveHostVisible = hostVisible && lifecycleStarted
    val visibility = if (!effectiveHostVisible || parent?.visible == false) {
        MobileWidgetVisibility(visible = false, sizeVisible = 0f)
    } else {
        MobileWidgetVisibility(
            visible = true,
            sizeVisible = parent?.sizeVisible?.takeIf { it > 0f } ?: 2f,
        )
    }
    CompositionLocalProvider(LocalThreadWidgetVisibility provides visibility, content = content)
}

/**
 * Refines an outer [LocalThreadWidgetVisibility] with coarse (`0`/`1`/`2`) viewport scroll visibility
 * so offscreen widgets inside tall feed rows pause immediately without per-pixel recomposition churn.
 * Outside a feed container (`LocalThreadWidgetVisibility.current == null`), passes `null` through unchanged.
 */
@Composable
fun ProvideViewportWidgetVisibility(
    modifier: Modifier = Modifier,
    content: @Composable () -> Unit,
) {
    val outer = LocalThreadWidgetVisibility.current
    if (outer == null) {
        Box(modifier = modifier) { content() }
        return
    }
    var viewportBucket by remember { mutableStateOf<Int?>(null) }
    val effective = when {
        !outer.visible -> MobileWidgetVisibility(visible = false, sizeVisible = 0f)
        viewportBucket != null -> MobileWidgetVisibility(
            visible = viewportBucket!! > 0,
            sizeVisible = viewportBucket!!.toFloat(),
        )
        else -> outer
    }
    Box(
        modifier = modifier.onGloballyPositioned { coords ->
            if (!coords.isAttached) {
                if (viewportBucket != 0) viewportBucket = 0
                return@onGloballyPositioned
            }
            val itemHeightPx = coords.size.height.toFloat()
            val rootHeightPx = coords.findRootCoordinates().size.height.toFloat()
            if (itemHeightPx > 0f && rootHeightPx > 0f) {
                val bounds = coords.boundsInRoot()
                val visiblePx = computeViewportVisibleHeightPx(bounds.top, bounds.bottom, rootHeightPx)
                val nextBucket = quantizeMobileWidgetVisibilityBucket(visiblePx, itemHeightPx)
                if (viewportBucket != nextBucket) viewportBucket = nextBucket
            }
        },
    ) {
        CompositionLocalProvider(LocalThreadWidgetVisibility provides effective, content = content)
    }
}

data class WidgetWebViewSlotRegistration(
    val visible: Boolean,
    val streaming: Boolean,
    val sizeVisible: Float? = null,
)

private data class SlotEntry(
    val id: String,
    var visible: Boolean,
    var streaming: Boolean,
    var sizeVisible: Float,
    var touchSeq: Long,
)

/**
 * Caps active live-visual WebViews (<=2 normal, <=1 memory warning, 0 backgrounded) and preserves
 * exact measured heights across dehydration/rehydration.
 * Ported from `apps/mobile/src/features/threads/widgetWebViewLru.ts:WidgetWebViewLruPool`.
 */
class WidgetWebViewLruPool(
    private val scheduleTimer: (delayMs: Long, action: () -> Unit) -> (() -> Unit) = ::defaultMainThreadTimer,
) {
    private val lock = Any()
    private val entries = LinkedHashMap<String, SlotEntry>()
    private val hydrateCancels = HashMap<String, () -> Unit>()
    private var activeIds: Set<String> = emptySet()
    private val listeners = LinkedHashSet<() -> Unit>()
    private val cachedHeights = LinkedHashMap<String, Int>()
    private var touchCounter: Long = 0L
    private var memoryWarning: Boolean = false
    private var backgrounded: Boolean = false
    private var resumeCapLimit: Int? = null

    fun getCap(): Int = synchronized(lock) { getCapLocked() }

    private fun getCapLocked(): Int {
        if (backgrounded) return MAX_ACTIVE_MOBILE_WEBVIEWS_BACKGROUND
        val baseCap = if (memoryWarning) {
            MAX_ACTIVE_MOBILE_WEBVIEWS_MEMORY_WARNING
        } else {
            MAX_ACTIVE_MOBILE_WEBVIEWS_NORMAL
        }
        val resumeCap = resumeCapLimit
        return if (resumeCap == null) baseCap else min(baseCap, resumeCap)
    }

    fun isMemoryWarningActive(): Boolean = synchronized(lock) { memoryWarning }

    fun isBackgrounded(): Boolean = synchronized(lock) { backgrounded }

    fun isActive(id: String): Boolean = synchronized(lock) { id in activeIds }

    fun getActiveCount(): Int = synchronized(lock) { activeIds.size }

    fun getActiveIds(): List<String> = synchronized(lock) { activeIds.toList() }

    private fun clearHydrateTimerLocked(id: String) {
        hydrateCancels.remove(id)?.invoke()
    }

    fun updateSlot(
        id: String,
        input: WidgetWebViewSlotRegistration,
        debounceHydrationMs: Long = 0L,
    ): Boolean {
        val toNotify: List<() -> Unit>?
        val activeNow: Boolean
        synchronized(lock) {
            val normalizedSizeVisible = when {
                input.sizeVisible != null && input.sizeVisible.isFinite() -> max(0f, input.sizeVisible)
                input.visible -> 1f
                else -> 0f
            }
            val existing = entries[id]
            if (existing != null) {
                val enteredFromOffscreen = !existing.visible && input.visible
                val gainedVisibility = enteredFromOffscreen ||
                    (!existing.streaming && input.streaming) ||
                    normalizedSizeVisible > existing.sizeVisible
                if (!input.visible && !input.streaming) {
                    clearHydrateTimerLocked(id)
                }
                if (debounceHydrationMs > 0L &&
                    enteredFromOffscreen &&
                    !input.streaming &&
                    id !in activeIds
                ) {
                    existing.streaming = input.streaming
                    existing.sizeVisible = normalizedSizeVisible
                    if (!hydrateCancels.containsKey(id)) {
                        hydrateCancels[id] = scheduleTimer(debounceHydrationMs) {
                            val listenersToNotify = synchronized(lock) {
                                hydrateCancels.remove(id)
                                val current = entries[id] ?: return@synchronized null
                                current.visible = true
                                current.touchSeq = ++touchCounter
                                reconcileLocked().second
                            }
                            listenersToNotify?.forEach { it() }
                        }
                    }
                    return id in activeIds
                }
                clearHydrateTimerLocked(id)
                existing.visible = input.visible
                existing.streaming = input.streaming
                existing.sizeVisible = normalizedSizeVisible
                if (gainedVisibility) {
                    existing.touchSeq = ++touchCounter
                }
            } else {
                clearHydrateTimerLocked(id)
                entries[id] = SlotEntry(
                    id = id,
                    visible = input.visible,
                    streaming = input.streaming,
                    sizeVisible = normalizedSizeVisible,
                    touchSeq = ++touchCounter,
                )
            }
            toNotify = reconcileLocked().second
            activeNow = id in activeIds
        }
        toNotify?.forEach { it() }
        return activeNow
    }

    fun touchSlot(id: String): Boolean {
        val toNotify: List<() -> Unit>?
        val activeNow: Boolean
        synchronized(lock) {
            val existing = entries[id] ?: return false
            clearHydrateTimerLocked(id)
            existing.visible = true
            existing.touchSeq = ++touchCounter
            toNotify = reconcileLocked().second
            activeNow = id in activeIds
        }
        toNotify?.forEach { it() }
        return activeNow
    }

    fun unregisterSlot(id: String) {
        val toNotify = synchronized(lock) {
            clearHydrateTimerLocked(id)
            if (entries.remove(id) == null) return
            reconcileLocked().second
        }
        toNotify?.forEach { it() }
    }

    fun setMemoryWarning(active: Boolean): Int {
        val (evicted, toNotify) = synchronized(lock) {
            memoryWarning = active
            reconcileLocked()
        }
        toNotify?.forEach { it() }
        return evicted
    }

    fun setAppState(state: String): Int = setAppState(backgrounded = state == "background")

    fun setAppState(backgrounded: Boolean): Int {
        val (evicted, toNotify) = synchronized(lock) {
            if (backgrounded == this.backgrounded && resumeCapLimit == null) {
                return 0
            }
            this.backgrounded = backgrounded
            this.resumeCapLimit = null
            reconcileLocked()
        }
        toNotify?.forEach { it() }
        return evicted
    }

    fun stepForegroundRestore(slotBudget: Int?): Int {
        val (evicted, toNotify) = synchronized(lock) {
            if (backgrounded && slotBudget != null) {
                backgrounded = false
            }
            resumeCapLimit = slotBudget
            reconcileLocked()
        }
        toNotify?.forEach { it() }
        return evicted
    }

    fun getCachedHeight(id: String): Int? = synchronized(lock) { cachedHeights[id] }

    fun setCachedHeight(id: String, height: Int) {
        if (height <= 0) return
        setCachedHeight(id, height.toDouble())
    }

    fun setCachedHeight(id: String, height: Double) {
        if (!height.isFinite() || height <= 0.0) return
        val rounded = ceil(height).toInt()
        synchronized(lock) {
            if (cachedHeights.containsKey(id)) {
                cachedHeights.remove(id)
            } else if (cachedHeights.size >= MAX_CACHED_WIDGET_HEIGHTS) {
                val oldestKey = cachedHeights.keys.firstOrNull()
                if (oldestKey != null) {
                    cachedHeights.remove(oldestKey)
                }
            }
            cachedHeights[id] = rounded
        }
    }

    fun subscribe(listener: () -> Unit): () -> Unit {
        synchronized(lock) {
            listeners.add(listener)
        }
        return {
            synchronized(lock) {
                listeners.remove(listener)
            }
        }
    }

    fun reset() {
        val toNotify = synchronized(lock) {
            for (cancel in hydrateCancels.values) {
                cancel()
            }
            hydrateCancels.clear()
            entries.clear()
            activeIds = emptySet()
            cachedHeights.clear()
            touchCounter = 0L
            memoryWarning = false
            backgrounded = false
            resumeCapLimit = null
            listeners.toList()
        }
        toNotify.forEach { it() }
    }

    private fun reconcileLocked(): Pair<Int, List<() -> Unit>?> {
        val cap = getCapLocked()
        val nextActive = LinkedHashSet<String>()
        if (cap > 0) {
            val candidates = entries.values
                .filter { it.visible || it.streaming }
                .sortedWith(
                    compareByDescending<SlotEntry> { it.streaming }
                        .thenByDescending { it.visible }
                        .thenByDescending { it.sizeVisible }
                        .thenByDescending { it.touchSeq },
                )
            val limit = min(candidates.size, cap)
            for (index in 0 until limit) {
                nextActive.add(candidates[index].id)
            }
        }

        var evicted = 0
        for (activeId in activeIds) {
            if (activeId !in nextActive) {
                evicted += 1
            }
        }
        val changed = evicted > 0 || nextActive.size != activeIds.size
        if (changed) {
            activeIds = nextActive
            return evicted to listeners.toList()
        }
        return 0 to null
    }
}

private fun defaultMainThreadTimer(delayMs: Long, action: () -> Unit): () -> Unit {
    val mainLooper = runCatching { Looper.getMainLooper() }.getOrNull()
    if (mainLooper == null) {
        action()
        return {}
    }
    val handler = Handler(mainLooper)
    val runnable = Runnable { action() }
    handler.postDelayed(runnable, delayMs)
    return { handler.removeCallbacks(runnable) }
}

val mobileWidgetWebViewLru: WidgetWebViewLruPool = WidgetWebViewLruPool()

private val processLifecycleAttached = AtomicBoolean(false)

internal fun ensureProcessLifecycleAttached() {
    if (!processLifecycleAttached.compareAndSet(false, true)) return
    runCatching {
        val mainLooper = Looper.getMainLooper() ?: return
        val handler = Handler(mainLooper)
        var pendingRestore: Runnable? = null
        val observer = object : DefaultLifecycleObserver {
            override fun onStop(owner: LifecycleOwner) {
                pendingRestore?.let(handler::removeCallbacks)
                pendingRestore = null
                mobileWidgetWebViewLru.setAppState(backgrounded = true)
            }

            override fun onStart(owner: LifecycleOwner) {
                pendingRestore?.let(handler::removeCallbacks)
                mobileWidgetWebViewLru.stepForegroundRestore(1)
                if (MAX_ACTIVE_MOBILE_WEBVIEWS_NORMAL > 1) {
                    val step = Runnable {
                        pendingRestore = null
                        if (!mobileWidgetWebViewLru.isBackgrounded()) {
                            mobileWidgetWebViewLru.stepForegroundRestore(null)
                        }
                    }
                    pendingRestore = step
                    handler.postDelayed(step, 16L)
                } else {
                    mobileWidgetWebViewLru.stepForegroundRestore(null)
                }
            }
        }
        ProcessLifecycleOwner.get().lifecycle.addObserver(observer)
    }
}

fun evictWidgetWebViewsOnMemoryWarning(): Int = mobileWidgetWebViewLru.setMemoryWarning(true)

fun clearWidgetWebViewMemoryWarning(): Int = mobileWidgetWebViewLru.setMemoryWarning(false)

fun getCachedWidgetHeight(id: String): Int? = mobileWidgetWebViewLru.getCachedHeight(id)

fun setCachedWidgetHeight(id: String, height: Int) {
    mobileWidgetWebViewLru.setCachedHeight(id, height)
}

@Composable
fun rememberWidgetWebViewSlot(
    id: String,
    enabled: Boolean = true,
    visible: Boolean,
    streaming: Boolean,
    sizeVisible: Float? = null,
    pool: WidgetWebViewLruPool = mobileWidgetWebViewLru,
): Boolean {
    var active by remember(pool, id, enabled) {
        mutableStateOf(if (enabled) pool.isActive(id) else false)
    }

    DisposableEffect(pool, id, enabled) {
        if (!enabled) {
            active = false
            return@DisposableEffect onDispose {}
        }
        if (pool === mobileWidgetWebViewLru) {
            ensureProcessLifecycleAttached()
        }
        val unsubscribe = pool.subscribe {
            active = pool.isActive(id)
        }
        active = pool.isActive(id)
        onDispose {
            unsubscribe()
            pool.unregisterSlot(id)
        }
    }

    LaunchedEffect(pool, id, enabled, visible, streaming, sizeVisible) {
        if (!enabled) return@LaunchedEffect
        active = pool.updateSlot(
            id = id,
            input = WidgetWebViewSlotRegistration(
                visible = visible,
                streaming = streaming,
                sizeVisible = sizeVisible,
            ),
            debounceHydrationMs = MOBILE_WIDGET_HYDRATION_DEBOUNCE_MS,
        )
    }

    return active
}
