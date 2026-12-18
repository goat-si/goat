package expo.modules.goatthreadfeed

import android.content.ComponentCallbacks2
import android.content.Context
import android.content.res.Configuration
import android.os.Handler
import android.os.Looper
import android.util.Log
import android.util.LruCache
import android.view.GestureDetector
import android.view.MotionEvent
import android.view.View
import android.view.ViewConfiguration
import android.view.ViewGroup
import android.view.inputmethod.InputMethodManager
import androidx.recyclerview.widget.LinearLayoutManager
import androidx.recyclerview.widget.RecyclerView
import com.facebook.react.bridge.ReadableArray
import com.facebook.react.bridge.ReadableMap
import com.facebook.react.bridge.ReadableType
import expo.modules.kotlin.AppContext
import expo.modules.kotlin.viewevent.EventDispatcher
import expo.modules.kotlin.views.ExpoView
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicReference

/** Payload for an in-place streaming rebind: the holder keeps its views and takes the new text. */
private data class TailPayload(val lane: FeedLane)

private val TAIL_TEXT = TailPayload(FeedLane.TEXT)
private val TAIL_OUTPUT = TailPayload(FeedLane.OUTPUT)

private fun tailPayload(lane: FeedLane): TailPayload =
  if (lane == FeedLane.TEXT) TAIL_TEXT else TAIL_OUTPUT

private const val LOG_TAG = "GoatThreadFeed"
private const val BLOCK_TEXT_CACHE_MAX_CHARS = 256 * 1024

/**
 * The native thread / GOAT Bot feed: every row is a native view; React Native only sends row batches and
 * receives typed events.
 */
class GoatThreadFeedView(context: Context, appContext: AppContext) : ExpoView(context, appContext), FeedHolderHost {
  // React Native drops requestLayout() from views it manages, so without this the RecyclerView never runs the layout
  // pass that binds rows after a batch: the list keeps its size but shows nothing (#5914). ExpoView measures and lays
  // itself out again, inside the size Yoga gave it, whenever a child asks.
  override val shouldUseAndroidLayout = true

  private val onHistoryEdge by EventDispatcher()
  private var earlierArmed = true
  private var historyDrag = false
  private var reportedHistory: Triple<String, Int, Boolean>? = null
  private var refreshStart: Pair<Float, Float>? = null
  var historyMode = "none"
    set(value) {
      if (field == value) return
      field = value
      reportedHistory = null
      refreshStart = null
      list.post { reportHistory() }
    }
  private val onApprovalDecision by EventDispatcher()
  private val onSteer by EventDispatcher()
  private val onOpenThread by EventDispatcher()
  private val onOpenArtifact by EventDispatcher()
  private val onUseArtifactTemplate by EventDispatcher()
  private val onOpenFileLink by EventDispatcher()
  private val onOpenLink by EventDispatcher()
  private val onOpenMedia by EventDispatcher()
  private val onOpenTurnDiff by EventDispatcher()
  private val onCopyCode by EventDispatcher()
  private val onToggleRow by EventDispatcher()
  private val onWebViewMessage by EventDispatcher()
  private val onScrollPositionChange by EventDispatcher()
  private val onVisibleRangeChange by EventDispatcher()
  private val onBackgroundTap by EventDispatcher()
  private val onRowAction by EventDispatcher()

  private val model = FeedModel()
  private val decoder = Executors.newSingleThreadExecutor()
  private val main = Handler(Looper.getMainLooper())
  /** Latched terminal pipeline failure: never recreate a fresh revision-0 backend while UI holds earlier rows. */
  private val pipelineFailureCode = AtomicReference<String?>(null)
  private val backendLock = Any()
  private var backend: FeedReducerBackend? = null
  private val anchor = PinnedTailAnchor()
  override var theme: FeedTheme = FeedTheme.FALLBACK
    private set
  override val webViews = FeedWebViewPool(context)
  private val markdownCaches = HashMap<String, MarkdownCache>()
  private val blockTextCache = object : LruCache<Any, CharSequence>(BLOCK_TEXT_CACHE_MAX_CHARS) {
    override fun sizeOf(key: Any, value: CharSequence): Int = maxOf(1, value.length)
  }
  private val touchSlop = ViewConfiguration.get(context).scaledTouchSlop
  private val markdownViewPool = MarkdownBlockViewPool(touchSlop)
  private val collapsedOverrides = HashMap<String, Boolean>()
  private val stableIds = HashMap<String, Long>()
  private var nextStableId = 1L
  private var userScrolling = false
  private var keyboardDismissMode = "none"
  /** Total side padding of the content column in px; each holder keeps its own 16 dp gutter inside it. */
  private var paddingLeftPx = 0
  private var paddingRightPx = 0
  private var lastVisibleRange: Pair<String?, String?>? = null
  private var lastThemeJson: String? = null

  private val density = resources.displayMetrics.density
  private val dp1 = (1f * density).toInt()
  private val dp16 = (16f * density).toInt()
  private val dp40 = (40f * density).toInt()
  private val dp72 = (72f * density).toInt()
  private val dp80 = (80f * density).toInt()
  private val dp160 = (160f * density).toInt()

  private var pendingFollowTail = false
  private var pendingVisibleRange = false
  private var framePostScheduled = false
  private val framePostRunnable = Runnable {
    framePostScheduled = false
    val doFollow = pendingFollowTail
    val doVisible = pendingVisibleRange
    pendingFollowTail = false
    pendingVisibleRange = false
    // Always follow tail before computing/emitting the visible range.
    if (doFollow) followTailIfPinned()
    if (doVisible) emitVisibleRange()
  }

  private val layout = LinearLayoutManager(context).apply { stackFromEnd = true }
  private val adapter = FeedAdapter()
  private val list = RecyclerView(context).apply {
    layoutManager = layout
    // No change animation: a rebind keeps the same holder instead of cross-fading a copy.
    itemAnimator = null
    clipToPadding = false
    overScrollMode = View.OVER_SCROLL_IF_CONTENT_SCROLLS
    setItemViewCacheSize(8)
    for (kind in FeedKind.ENTRIES) {
      if (!kind.isWebView) {
        recycledViewPool.setMaxRecycledViews(kind.ordinal, 16)
      }
    }
  }

  private val memory = object : ComponentCallbacks2 {
    override fun onTrimMemory(level: Int) {
      if (level >= ComponentCallbacks2.TRIM_MEMORY_RUNNING_LOW) {
        FeedMath.shared.trimMemory()
        blockTextCache.evictAll()
        markdownViewPool.clear()
      }
      webViewPressureForTrimLevel(level)?.let(webViews::setPressure)
    }
    override fun onConfigurationChanged(newConfig: Configuration) = Unit
    @Deprecated("Deprecated in Java")
    override fun onLowMemory() {
      FeedMath.shared.trimMemory()
      blockTextCache.evictAll()
      markdownViewPool.clear()
      webViews.setPressure(WebViewPressure.MEMORY_WARNING)
    }
  }

  init {
    webViews.enabled = false
    webViews.visible = { id -> isShown && windowVisibility == View.VISIBLE && holderFor(id)?.itemView?.isShown == true }
    adapter.setHasStableIds(true)
    list.adapter = adapter
    addView(list, ViewGroup.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT))
    list.addOnScrollListener(object : RecyclerView.OnScrollListener() {
      override fun onScrollStateChanged(recyclerView: RecyclerView, newState: Int) {
        if (newState == RecyclerView.SCROLL_STATE_DRAGGING) {
          userScrolling = true
          historyDrag = true
          if (keyboardDismissMode != "none") hideKeyboard()
        } else if (newState == RecyclerView.SCROLL_STATE_IDLE) {
          userScrolling = false
          if (historyDrag) finishHistoryDrag()
          historyDrag = false
          emitVisibleRange()
        }
      }

      override fun onScrolled(recyclerView: RecyclerView, dx: Int, dy: Int) {
        if (historyMode == "earlier" && !earlierArmed && distanceFromStart() > dp160) earlierArmed = true
        val event = anchor.scrolled(
          recyclerView.computeVerticalScrollOffset().toDouble(),
          recyclerView.computeVerticalScrollRange().toDouble(),
          recyclerView.computeVerticalScrollExtent().toDouble(),
          userScrolling,
        )
        event?.let { onScrollPositionChange(mapOf("pinned" to it.pinned, "nearBottom" to it.nearBottom)) }
      }
    })
    // Items measure themselves after binding; a pinned feed follows every layout that grows the list.
    list.addOnLayoutChangeListener { _, left, top, right, bottom, oldLeft, oldTop, oldRight, oldBottom ->
      followTailIfPinned()
      if (pendingVisibleRange || left != oldLeft || top != oldTop || right != oldRight || bottom != oldBottom) {
        if (!list.isComputingLayout && !list.hasPendingAdapterUpdates()) {
          pendingVisibleRange = false
          emitVisibleRange()
        } else {
          scheduleFramePost(visibleRange = true)
        }
      }
    }
    // A tap on no row (empty space) is reported, e.g. to dismiss the keyboard; rows keep their own touches.
    val taps = GestureDetector(context, object : GestureDetector.SimpleOnGestureListener() {
      override fun onSingleTapUp(event: MotionEvent): Boolean {
        if (list.findChildViewUnder(event.x, event.y) == null) onBackgroundTap(emptyMap())
        return false
      }
    })
    list.addOnItemTouchListener(object : RecyclerView.SimpleOnItemTouchListener() {
      override fun onInterceptTouchEvent(recyclerView: RecyclerView, event: MotionEvent): Boolean {
        taps.onTouchEvent(event)
        if (historyMode == "refresh") trackRefresh(event)
        return false
      }
    })
    webViews.onEvicted = { rowId -> holderFor(rowId)?.let { (it as? WebViewHolder)?.showRestore() } }
    webViews.onMessage = { rowId, data -> emit("onWebViewMessage", mapOf("rowId" to rowId, "data" to data)) }
    webViews.onOpenLink = { rowId, url -> emit("onOpenLink", mapOf("rowId" to rowId, "url" to url)) }
  }

  private fun scheduleFramePost(followTail: Boolean = false, visibleRange: Boolean = false) {
    if (followTail) pendingFollowTail = true
    if (visibleRange) pendingVisibleRange = true
    if (!framePostScheduled) {
      framePostScheduled = true
      list.post(framePostRunnable)
    }
  }

  private fun clearPendingFramePosts() {
    list.removeCallbacks(framePostRunnable)
    framePostScheduled = false
    pendingFollowTail = false
    pendingVisibleRange = false
  }

  override fun onAttachedToWindow() {
    super.onAttachedToWindow()
    context.registerComponentCallbacks(memory)
    updateWindow(windowVisibility)
  }

  override fun onDetachedFromWindow() {
    clearPendingFramePosts()
    context.unregisterComponentCallbacks(memory)
    webViews.suspendViews()
    super.onDetachedFromWindow()
  }

  override fun onWindowVisibilityChanged(visibility: Int) {
    super.onWindowVisibilityChanged(visibility)
    updateWindow(visibility)
  }

  private fun updateWindow(visibility: Int) {
    if (visibility == View.VISIBLE && isAttachedToWindow && !decoder.isShutdown) {
      SharedFeedWebViewCoordinator.foreground()
      webViews.enabled = true
    } else {
      webViews.suspendViews()
    }
  }

  fun cleanup() {
    // shutdown() (not shutdownNow()) lets a queued batch run, so its promise is still answered.
    clearPendingFramePosts()
    blockTextCache.evictAll()
    markdownViewPool.clear()
    decoder.shutdown()
    webViews.suspendViews()
  }

  // Props

  fun setThemeJson(json: String) {
    // Parent re-renders pass the same theme again; only a real change rebinds every row.
    if (json == lastThemeJson) return
    theme = FeedTheme.decode(json) ?: return
    lastThemeJson = json
    blockTextCache.evictAll()
    setBackgroundColor(theme.canvasColor)
    adapter.notifyItemRangeChanged(0, model.rows.size)
  }

  fun setContentInsets(top: Int? = null, bottom: Int? = null) {
    val nextLeft = sidePadding(paddingLeftPx)
    val nextTop = top ?: list.paddingTop
    val nextRight = sidePadding(paddingRightPx)
    val nextBottom = bottom ?: list.paddingBottom
    if (nextLeft == list.paddingLeft && nextTop == list.paddingTop &&
      nextRight == list.paddingRight && nextBottom == list.paddingBottom
    ) return
    // The last page removes the control. RecyclerView can otherwise shift
    // the visible children again while settling its new padding.
    val held = if (!anchor.pinned && nextTop != list.paddingTop) visibleAnchor() else null
    list.setPadding(nextLeft, nextTop, nextRight, nextBottom)
    val result = anchor.insetChanged(list.computeVerticalScrollRange().toDouble(), list.computeVerticalScrollExtent().toDouble())
    if (result.target != null) scrollToEnd()
    else if (held != null) model.position(held.first)?.let { layout.scrollToPositionWithOffset(it, held.second - list.paddingTop) }
    result.emit?.let { onScrollPositionChange(mapOf("pinned" to it.pinned, "nearBottom" to it.nearBottom)) }
  }

  /** Total side padding in px (the default is the holders' own 16 dp gutter). */
  fun setContentPadding(left: Int? = null, right: Int? = null) {
    paddingLeftPx = left ?: paddingLeftPx
    paddingRightPx = right ?: paddingRightPx
    val nextLeft = sidePadding(paddingLeftPx)
    val nextRight = sidePadding(paddingRightPx)
    if (nextLeft == list.paddingLeft && nextRight == list.paddingRight) return
    list.setPadding(nextLeft, list.paddingTop, nextRight, list.paddingBottom)
  }

  private fun sidePadding(total: Int): Int = maxOf(0, total - dp16)

  fun setKeyboardDismissMode(mode: String) { keyboardDismissMode = mode }

  fun setKeyboardLiftMode(mode: String) { anchor.liftMode = KeyboardLiftMode.of(mode) }

  // Batches

  private fun acquireBackend(): FeedReducerBackend = synchronized(backendLock) {
    pipelineFailureCode.get()?.let { code ->
      throw FeedBackendException(code, "GoatThreadFeed pipeline previously failed ($code)")
    }
    backend?.let { return it }
    val created = FeedReducerRegistry.makeBackend()
      ?: throw FeedBackendException("ERR_FEED_BACKEND_UNAVAILABLE", "GoatThreadFeed Rust reducer backend is unavailable")
    backend = created
    created
  }

  private fun latchPipelineFailure(code: String) {
    synchronized(backendLock) {
      pipelineFailureCode.compareAndSet(null, code)
      backend = null
    }
  }

  /** Reduces a legacy JSON batch off the main thread in Rust, then commits precomputed commands on main. */
  fun applyRowBatch(json: String, resolve: (Map<String, Any>) -> Unit, reject: (code: String, message: String) -> Unit) {
    runRowBatch(
      payload = json,
      decoder = decoder::execute,
      main = main::post,
      latchedFailureCode = pipelineFailureCode::get,
      latchFailure = ::latchPipelineFailure,
      reduce = { raw -> acquireBackend().applyBatchJson(raw) },
      commitOnMain = ::commitOutcomeOnMain,
      settlement = BatchSettlement(resolve, reject),
      log = { message -> Log.w(LOG_TAG, message) },
    )
  }

  /** Reduces a structured ReadableMap batch off the main thread in Rust (zero JSON.stringify, zero main-thread copy). */
  fun applyRowBatch(batch: ReadableMap, resolve: (Map<String, Any>) -> Unit, reject: (code: String, message: String) -> Unit) {
    runRowBatch(
      payload = batch,
      decoder = decoder::execute,
      main = main::post,
      latchedFailureCode = pipelineFailureCode::get,
      latchFailure = ::latchPipelineFailure,
      reduce = { readable ->
        val structured = readableMapToBridgeMapBounded(readable)
        acquireBackend().applyBatchStructured(structured)
      },
      commitOnMain = ::commitOutcomeOnMain,
      settlement = BatchSettlement(resolve, reject),
      log = { message -> Log.w(LOG_TAG, message) },
    )
  }

  /** Synchronous helper for isolated Robolectric UI tests (`GoatThreadFeedViewTest.kt`). */
  fun apply(decoded: JsonValue?): Map<String, Any> {
    if (decoded == null || pipelineFailureCode.get() != null) {
      return mapOf("accepted" to false, "revision" to model.revision, "reason" to FeedRejection.INVALID.wire, "opIndex" to -1)
    }
    val outcome = try {
      val map = decoded.toBridgeValue() as? Map<String, Any?>
        ?: return mapOf("accepted" to false, "revision" to model.revision, "reason" to FeedRejection.INVALID.wire, "opIndex" to -1)
      acquireBackend().applyBatchStructured(map)
    } catch (_: Throwable) {
      return mapOf("accepted" to false, "revision" to model.revision, "reason" to FeedRejection.INVALID.wire, "opIndex" to -1)
    }
    return commitOutcomeOnMain(outcome)
  }

  private fun commitOutcomeOnMain(outcome: FeedBackendOutcome): Map<String, Any> {
    pipelineFailureCode.get()?.let { code ->
      throw FeedBackendException(code, "GoatThreadFeed pipeline failed before commit")
    }
    return when (outcome) {
      is FeedBackendOutcome.Rejected ->
        mapOf("accepted" to false, "revision" to outcome.revision, "reason" to outcome.reason.wire, "opIndex" to outcome.opIndex)
      is FeedBackendOutcome.Applied -> {
        val delta = outcome.delta
        val beforeCount = model.rows.size
        val held = if (anchor.pinned || !delta.commands.prepended) null else visibleAnchor()
        // Capture pre-commit text reference for single-row streaming TEXT append so MarkdownCache verifies in O(1).
        val singleAppend = if (
          !delta.diff.reset &&
          !delta.commands.structural &&
          delta.commands.updatedPositions.isEmpty() &&
          delta.textDeltas.size == 1
        ) {
          delta.textDeltas[0] as? FeedTextLaneDelta.Append
        } else {
          null
        }
        val singleAppendPrev = if (singleAppend != null && singleAppend.lane == FeedLane.TEXT) {
          model.row(singleAppend.id)?.text?.value
        } else {
          null
        }
        if (!model.commit(delta)) {
          latchPipelineFailure("ERR_FEED_APPLY")
          throw FeedBackendException("ERR_FEED_APPLY", "GoatThreadFeed view mirror diverged from reducer")
        }
        if (singleAppend != null && singleAppendPrev != null) {
          val next = model.rows.getOrNull(singleAppend.position)?.text?.value
          if (next != null) markdownCaches[singleAppend.id]?.markExactAppend(singleAppendPrev, next)
        }
        update(beforeCount, delta)
        if (held != null) {
          model.position(held.first)?.let { layout.scrollToPositionWithOffset(it, held.second - list.paddingTop) }
        }
        mapOf("accepted" to true, "revision" to delta.revision)
      }
    }
  }

  private fun update(beforeCount: Int, delta: FeedAppliedDelta) {
    val diff = delta.diff
    val commands = delta.commands
    if (commands.reset || diff.reset || diff.inserted.isNotEmpty() || diff.removed.isNotEmpty()) {
      lastVisibleRange = null
    }
    if (commands.reset) {
      for (id in commands.resetForgottenIds) forget(id)
      val clearedOverrides = if (commands.resetKeptSameKindCount > 0 && collapsedOverrides.isNotEmpty()) {
        HashSet(collapsedOverrides.keys)
      } else {
        emptySet()
      }
      collapsedOverrides.clear()
      if (commands.resetKeptSameKindCount == 0) {
        // Completely disjoint reset (e.g. thread switch): O(1) range replace and full cache clear.
        markdownCaches.clear()
        if (beforeCount > 0) adapter.notifyItemRangeRemoved(0, beforeCount)
        if (model.rows.isNotEmpty()) adapter.notifyItemRangeInserted(0, model.rows.size)
      } else {
        // Overlapping reset: apply Rust precomputed O(N log N) LIS edit script while preserving
        // warm MarkdownCache entries for unchanged surviving rows.
        if (commands.resetRemovedPositionsDesc.isNotEmpty()) {
          notifyDescendingRemovals(commands.resetRemovedPositionsDesc)
        }
        if (commands.resetInsertedPositionsAsc.isNotEmpty()) {
          notifyAscendingInsertions(commands.resetInsertedPositionsAsc)
        }
        val alreadyRebound = HashSet<Int>(maxOf(4, (commands.resetReboundPositionsAsc.size * 4) / 3 + 1))
        for (pos in commands.resetReboundPositionsAsc) {
          alreadyRebound.add(pos)
          model.rows.getOrNull(pos)?.id?.let(markdownCaches::remove)
          adapter.notifyItemChanged(pos)
        }
        if (clearedOverrides.isNotEmpty()) {
          val insertedSet = commands.resetInsertedPositionsAsc.mapTo(HashSet()) { it.position }
          for (id in clearedOverrides) {
            val pos = model.position(id) ?: continue
            if (pos !in insertedSet && pos !in alreadyRebound) {
              adapter.notifyItemChanged(pos)
            }
          }
        }
      }
      followTailIfPinned()
      // A scroll asked for inside the layout that binds the new rows is dropped; follow again once they are measured.
      scheduleFramePost(followTail = true, visibleRange = true)
      return
    }
    // Removals by old position (last first), then inserts by new position (first first), then changes.
    if (commands.removedPositionsDesc.isNotEmpty()) {
      notifyDescendingRemovals(commands.removedPositionsDesc)
      diff.removed.forEach(::forget)
      diff.reloaded.forEach(::forget)
    }
    if (commands.insertedPositionsAsc.isNotEmpty()) {
      notifyAscendingInsertions(commands.insertedPositionsAsc)
    }
    for (item in commands.updatedPositions) {
      markdownCaches.remove(item.id)
      collapsedOverrides.remove(item.id)
      adapter.notifyItemChanged(item.position)
    }
    for (textUpdate in commands.textUpdates) {
      adapter.notifyItemChanged(textUpdate.position, tailPayload(textUpdate.lane))
    }
    if (commands.changesContentSize) {
      followTailIfPinned()
      // Rebound rows are measured in the next layout pass; follow again once their height is known.
      scheduleFramePost(followTail = true, visibleRange = true)
    } else {
      scheduleFramePost(visibleRange = true)
    }
  }

  /** Coalesces strictly descending removal positions into maximal contiguous range removals. */
  private fun notifyDescendingRemovals(positions: List<Int>) {
    var index = 0
    while (index < positions.size) {
      var runStart = positions[index]
      var count = 1
      while (index + count < positions.size && positions[index + count] == runStart - 1) {
        runStart--
        count++
      }
      adapter.notifyItemRangeRemoved(runStart, count)
      index += count
    }
  }

  /** Coalesces strictly ascending insertion positions into maximal contiguous range insertions. */
  private fun notifyAscendingInsertions(insertions: List<FeedRowPosition>) {
    var index = 0
    while (index < insertions.size) {
      val runStart = insertions[index].position
      var count = 1
      while (index + count < insertions.size && insertions[index + count].position == runStart + count) {
        count++
      }
      adapter.notifyItemRangeInserted(runStart, count)
      index += count
    }
  }

  private fun forget(id: String) {
    markdownCaches.remove(id)
    collapsedOverrides.remove(id)
    stableIds.remove(id)
    webViews.remove(id)
  }

  // Scrolling

  private fun visibleAnchor(): Pair<String, Int>? {
    val first = layout.findFirstVisibleItemPosition()
    val child = layout.findViewByPosition(first) ?: return null
    val id = (list.getChildViewHolder(child) as? FeedHolder)?.row?.id ?: return null
    return id to child.top
  }

  fun prepareForHistory(): Map<String, Any> {
    val held = visibleAnchor() ?: return emptyMap()
    earlierArmed = false
    anchor.unpin()?.let { onScrollPositionChange(mapOf("pinned" to it.pinned, "nearBottom" to it.nearBottom)) }
    return mapOf("rowId" to held.first, "top" to held.second / density)
  }

  private fun distanceFromStart(): Int {
    if (layout.findFirstVisibleItemPosition() != 0) return Int.MAX_VALUE
    return list.paddingTop - (layout.findViewByPosition(0)?.top ?: 0)
  }

  private fun reportHistory(action: String = "position") {
    if (historyMode == "none") return
    val held = visibleAnchor() ?: return
    val distance = distanceFromStart()
    if (distance > dp160) earlierArmed = true
    val position = Triple(held.first, held.second, distance <= dp1)
    if (action == "position" && position == reportedHistory) return
    reportedHistory = position
    onHistoryEdge(mapOf(
      "rowId" to held.first, "top" to held.second / density,
      "atStart" to position.third, "action" to action,
    ))
  }

  private fun finishHistoryDrag() {
    if (historyMode != "earlier" || !earlierArmed || anchor.pinned || distanceFromStart() > dp80) return
    if (list.computeVerticalScrollRange() - list.computeVerticalScrollExtent() <= dp40) return
    earlierArmed = false
    reportHistory("earlier")
  }

  // Observe without intercepting RecyclerView scrolling, selection or horizontal code drags.
  private fun trackRefresh(event: MotionEvent) {
    when (event.actionMasked) {
      MotionEvent.ACTION_DOWN -> refreshStart = if (!list.canScrollVertically(-1)) event.x to event.y else null
      MotionEvent.ACTION_CANCEL, MotionEvent.ACTION_POINTER_DOWN -> refreshStart = null
      MotionEvent.ACTION_MOVE -> refreshStart?.let { (x, y) ->
        val dx = kotlin.math.abs(event.x - x)
        if (dx > touchSlop && dx > event.y - y) refreshStart = null
      }
      MotionEvent.ACTION_UP -> {
        val start = refreshStart ?: return
        refreshStart = null
        val dy = event.y - start.second
        if (dy >= dp72 && dy > kotlin.math.abs(event.x - start.first) && !list.canScrollVertically(-1)) {
          reportHistory("refresh")
        }
      }
    }
  }

  private fun followTailIfPinned() {
    if (!anchor.pinned || model.rows.isEmpty()) return
    val target = anchor.contentChanged(list.computeVerticalScrollRange().toDouble(), list.computeVerticalScrollExtent().toDouble())
    if (target != null && list.canScrollVertically(1)) scrollToEnd()
  }

  private fun scrollToEnd() {
    if (model.rows.isEmpty()) return
    layout.scrollToPositionWithOffset(model.rows.size - 1, Int.MIN_VALUE / 2)
  }

  fun scrollToBottom() {
    // Re-arms the pin even after the user scrolled away, so the next streamed rows are followed.
    val result = anchor.repin(list.computeVerticalScrollRange().toDouble(), list.computeVerticalScrollExtent().toDouble())
    scrollToEnd()
    result.emit?.let { onScrollPositionChange(mapOf("pinned" to it.pinned, "nearBottom" to it.nearBottom)) }
  }

  /** Jump to a row: the pin releases so streaming leaves the reader there. False for an unknown row. */
  fun scrollToRow(rowId: String, position: String): Boolean {
    val index = model.position(rowId) ?: return false
    historyDrag = false
    anchor.unpin()?.let { onScrollPositionChange(mapOf("pinned" to it.pinned, "nearBottom" to it.nearBottom)) }
    val visible = list.height - list.paddingTop - list.paddingBottom
    val offset = when (position) {
      "center" -> visible / 3
      "bottom" -> visible * 2 / 3
      else -> 0
    }
    layout.scrollToPositionWithOffset(index, offset)
    scheduleFramePost(visibleRange = true)
    return true
  }

  /** First and last rows at least partly visible; sent only when they change. */
  private fun emitVisibleRange() {
    if (list.isComputingLayout || list.hasPendingAdapterUpdates() || list.height <= 0 || list.width <= 0) {
      pendingVisibleRange = true
      return
    }
    reportHistory()
    val first = layout.findFirstVisibleItemPosition()
    val last = layout.findLastVisibleItemPosition()
    val range = Pair(model.rows.getOrNull(first)?.id, model.rows.getOrNull(last)?.id)
    if (range == lastVisibleRange) return
    lastVisibleRange = range
    val payload = HashMap<String, Any>(3)
    range.first?.let { payload["firstRowId"] = it }
    range.second?.let { payload["lastRowId"] = it }
    payload["revision"] = model.revision
    onVisibleRangeChange(payload)
  }

  private fun hideKeyboard() {
    val manager = context.getSystemService(Context.INPUT_METHOD_SERVICE) as? InputMethodManager
    manager?.hideSoftInputFromWindow(windowToken, 0)
  }

  // WebViews

  fun evaluateInWebView(rowId: String, script: String, completion: (Boolean) -> Unit) =
    webViews.evaluate(rowId, script, completion)

  private fun holderFor(rowId: String): FeedHolder? =
    model.position(rowId)?.let { list.findViewHolderForAdapterPosition(it) as? FeedHolder }

  // FeedHolderHost

  override fun emit(event: String, payload: Map<String, Any?>) {
    val body = payload.filterValues { it != null }.mapValues { it.value!! }
    when (event) {
      "onApprovalDecision" -> onApprovalDecision(body)
      "onSteer" -> onSteer(body)
      "onOpenThread" -> onOpenThread(body)
      "onOpenArtifact" -> onOpenArtifact(body)
      "onUseArtifactTemplate" -> onUseArtifactTemplate(body)
      "onOpenFileLink" -> onOpenFileLink(body)
      "onOpenLink" -> onOpenLink(body)
      "onOpenMedia" -> onOpenMedia(body)
      "onOpenTurnDiff" -> onOpenTurnDiff(body)
      "onCopyCode" -> onCopyCode(body)
      "onToggleRow" -> onToggleRow(body)
      "onWebViewMessage" -> onWebViewMessage(body)
      "onRowAction" -> onRowAction(body)
    }
  }

  override fun isCollapsed(row: FeedRow): Boolean =
    collapsedOverrides[row.id] ?: (row.fields["collapsed"]?.bool ?: (row.kind == FeedKind.TOOL || row.kind == FeedKind.REASONING))

  override fun toggle(row: FeedRow, collapsed: Boolean) {
    collapsedOverrides[row.id] = collapsed
    model.position(row.id)?.let { adapter.notifyItemChanged(it) }
    emit("onToggleRow", mapOf("rowId" to row.id, "collapsed" to collapsed))
  }

  override fun markdown(rowId: String, text: String): Pair<List<MarkdownBlock>, Int> {
    val cache = markdownCaches.getOrPut(rowId) { MarkdownCache() }
    val blocks = cache.update(text)
    return blocks to cache.unchangedPrefix
  }

  override fun cachedBlockText(key: Any): CharSequence? = blockTextCache.get(key)

  override fun putCachedBlockText(key: Any, value: CharSequence) {
    if (value.length <= BLOCK_TEXT_CACHE_MAX_CHARS) {
      blockTextCache.put(key, value)
    }
  }

  override fun blockViewPool(): MarkdownBlockViewPool = markdownViewPool

  private inner class FeedAdapter : RecyclerView.Adapter<FeedHolder>() {
    override fun getItemCount() = model.rows.size

    override fun getItemId(position: Int): Long =
      stableIds.getOrPut(model.rows[position].id) { nextStableId++ }

    override fun getItemViewType(position: Int) = model.rows[position].kind.ordinal

    override fun onCreateViewHolder(parent: ViewGroup, viewType: Int): FeedHolder {
      val host = this@GoatThreadFeedView
      return when (val kind = FeedKind.ENTRIES[viewType]) {
        FeedKind.USER, FeedKind.ASSISTANT, FeedKind.REASONING -> MarkdownHolder(host, kind)
        FeedKind.TOOL -> ToolHolder(host)
        FeedKind.HTML_RENDER, FeedKind.MCP_APP -> WebViewHolder(host)
        else -> CardHolder(host, kind)
      }
    }

    override fun onViewAttachedToWindow(holder: FeedHolder) {
      if (holder is WebViewHolder) holder.syncSlot()
    }

    override fun onBindViewHolder(holder: FeedHolder, position: Int) = holder.bind(model.rows[position])

    override fun onBindViewHolder(holder: FeedHolder, position: Int, payloads: MutableList<Any>) {
      val row = model.rows[position]
      val count = payloads.size
      if (count == 1) {
        val single = payloads[0]
        if (single is TailPayload && holder.row?.id == row.id) {
          holder.updateText(row, single.lane)
          return
        }
        holder.bind(row)
        return
      }
      if (count == 0 || holder.row?.id != row.id) {
        holder.bind(row)
        return
      }
      var hasText = false
      var hasOutput = false
      for (i in 0 until count) {
        val p = payloads[i]
        if (p !is TailPayload) {
          holder.bind(row)
          return
        }
        if (p.lane == FeedLane.TEXT) hasText = true else hasOutput = true
      }
      if (hasText) holder.updateText(row, FeedLane.TEXT)
      if (hasOutput) holder.updateText(row, FeedLane.OUTPUT)
    }
  }
}

private const val MAX_BRIDGE_BYTES = 32L * 1024L * 1024L
private const val MAX_BRIDGE_KEY_BYTES = 16L * 1024L * 1024L
private const val MAX_BRIDGE_ARRAY_LEN = 65_536
private const val MAX_BRIDGE_NODES = 1_048_576
private const val MAX_BRIDGE_DEPTH = 16

private class ReadableBudget {
  var nodes = 0
  var keyBytes = 0L
  var valueBytes = 0L

  fun visitNode() {
    nodes += 1
    if (nodes > MAX_BRIDGE_NODES) {
      throw FeedBackendException("ERR_FEED_BATCH_TOO_LARGE", "structured batch exceeds $MAX_BRIDGE_NODES nodes")
    }
  }

  private fun utf8Length(s: String): Long {
    var i = 0
    val len = s.length
    var count = 0L
    while (i < len) {
      val ch = s[i]
      if (ch.code < 0x80) {
        count += 1L
      } else if (ch.code < 0x800) {
        count += 2L
      } else if (Character.isHighSurrogate(ch) && i + 1 < len && Character.isLowSurrogate(s[i + 1])) {
        count += 4L
        i++
      } else {
        count += 3L
      }
      i++
    }
    return count
  }

  fun addKeyUtf8(s: String) {
    keyBytes += utf8Length(s)
    if (keyBytes > MAX_BRIDGE_KEY_BYTES) {
      throw FeedBackendException("ERR_FEED_BATCH_TOO_LARGE", "structured batch keys exceed $MAX_BRIDGE_KEY_BYTES bytes")
    }
  }

  fun addValueUtf8(s: String?) {
    if (s == null) return
    valueBytes += utf8Length(s)
    if (valueBytes > MAX_BRIDGE_BYTES) {
      throw FeedBackendException("ERR_FEED_BATCH_TOO_LARGE", "structured batch exceeds $MAX_BRIDGE_BYTES bytes")
    }
  }
}

/**
 * Converts a React Native `ReadableMap` into a plain Kotlin `Map<String, Any?>` on the decoder
 * executor (never the main thread), enforcing hard node/depth/array/byte bounds before allocation
 * while preserving explicit nested `null` values (such as `afterId: null`) and missing keys.
 */
internal fun readableMapToBridgeMapBounded(map: ReadableMap): Map<String, Any?> =
  readableMapToBridgeMapBounded(map, ReadableBudget(), 0)

private fun readableMapToBridgeMapBounded(
  map: ReadableMap,
  budget: ReadableBudget,
  depth: Int,
): Map<String, Any?> {
  if (depth > MAX_BRIDGE_DEPTH) {
    throw FeedBackendException("ERR_FEED_BATCH_TOO_LARGE", "structured batch exceeds max depth $MAX_BRIDGE_DEPTH")
  }
  budget.visitNode()
  val out = LinkedHashMap<String, Any?>()
  val iter = map.keySetIterator()
  while (iter.hasNextKey()) {
    val key = iter.nextKey()
    budget.visitNode()
    budget.addKeyUtf8(key)
    out[key] = when (map.getType(key)) {
      ReadableType.Null -> null
      ReadableType.Boolean -> map.getBoolean(key)
      ReadableType.Number -> map.getDouble(key)
      ReadableType.String -> map.getString(key).also(budget::addValueUtf8)
      ReadableType.Map -> map.getMap(key)?.let { readableMapToBridgeMapBounded(it, budget, depth + 1) }
      ReadableType.Array -> map.getArray(key)?.let { readableArrayToBridgeListBounded(it, budget, depth + 1) }
    }
  }
  return out
}

private fun readableArrayToBridgeListBounded(
  array: ReadableArray,
  budget: ReadableBudget,
  depth: Int,
): List<Any?> {
  if (depth > MAX_BRIDGE_DEPTH) {
    throw FeedBackendException("ERR_FEED_BATCH_TOO_LARGE", "structured batch exceeds max depth $MAX_BRIDGE_DEPTH")
  }
  val size = array.size()
  if (size > MAX_BRIDGE_ARRAY_LEN) {
    throw FeedBackendException("ERR_FEED_BATCH_TOO_LARGE", "structured array length $size exceeds max $MAX_BRIDGE_ARRAY_LEN")
  }
  budget.visitNode()
  val out = ArrayList<Any?>(size)
  for (i in 0 until size) {
    budget.visitNode()
    out.add(
      when (array.getType(i)) {
        ReadableType.Null -> null
        ReadableType.Boolean -> array.getBoolean(i)
        ReadableType.Number -> array.getDouble(i)
        ReadableType.String -> array.getString(i).also(budget::addValueUtf8)
        ReadableType.Map -> array.getMap(i)?.let { readableMapToBridgeMapBounded(it, budget, depth + 1) }
        ReadableType.Array -> array.getArray(i)?.let { readableArrayToBridgeListBounded(it, budget, depth + 1) }
      },
    )
  }
  return out
}
