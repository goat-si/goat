package expo.modules.goatthreadfeed

import android.annotation.SuppressLint
import android.content.Context
import android.view.ViewGroup
import com.facebook.react.bridge.ReadableArray
import com.facebook.react.bridge.ReadableMap
import com.facebook.react.bridge.ReadableType
import expo.modules.kotlin.AppContext
import expo.modules.kotlin.viewevent.EventDispatcher
import expo.modules.kotlin.views.ExpoView
import si.goat.mobile.threadfeed.FeedBackendException
import si.goat.mobile.threadfeed.GoatThreadFeedCoreView

/** Thin ExpoView host delegating thread feed rendering and Rust batch reduction to :goat-thread-feed-core. */
@SuppressLint("ViewConstructor")
class GoatThreadFeedView(context: Context, appContext: AppContext) : ExpoView(context, appContext) {
  override val shouldUseAndroidLayout = true

  private val onHistoryEdge by EventDispatcher()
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

  private val coreView = GoatThreadFeedCoreView(context).apply {
    onHistoryEdge = { payload -> this@GoatThreadFeedView.onHistoryEdge(payload) }
    onApprovalDecision = { payload -> this@GoatThreadFeedView.onApprovalDecision(payload) }
    onSteer = { payload -> this@GoatThreadFeedView.onSteer(payload) }
    onOpenThread = { payload -> this@GoatThreadFeedView.onOpenThread(payload) }
    onOpenArtifact = { payload -> this@GoatThreadFeedView.onOpenArtifact(payload) }
    onUseArtifactTemplate = { payload -> this@GoatThreadFeedView.onUseArtifactTemplate(payload) }
    onOpenFileLink = { payload -> this@GoatThreadFeedView.onOpenFileLink(payload) }
    onOpenLink = { payload -> this@GoatThreadFeedView.onOpenLink(payload) }
    onOpenMedia = { payload -> this@GoatThreadFeedView.onOpenMedia(payload) }
    onOpenTurnDiff = { payload -> this@GoatThreadFeedView.onOpenTurnDiff(payload) }
    onCopyCode = { payload -> this@GoatThreadFeedView.onCopyCode(payload) }
    onToggleRow = { payload -> this@GoatThreadFeedView.onToggleRow(payload) }
    onWebViewMessage = { payload -> this@GoatThreadFeedView.onWebViewMessage(payload) }
    onScrollPositionChange = { payload -> this@GoatThreadFeedView.onScrollPositionChange(payload) }
    onVisibleRangeChange = { payload -> this@GoatThreadFeedView.onVisibleRangeChange(payload) }
    onBackgroundTap = { payload -> this@GoatThreadFeedView.onBackgroundTap(payload) }
    onRowAction = { payload -> this@GoatThreadFeedView.onRowAction(payload) }
  }

  init {
    addView(
      coreView,
      LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT),
    )
  }

  var historyMode: String
    get() = coreView.historyMode
    set(value) { coreView.historyMode = value }

  fun prepareForHistory() = coreView.prepareForHistory()
  fun setThemeJson(json: String) = coreView.setThemeJson(json)
  fun setContentInsets(top: Int? = null, bottom: Int? = null) = coreView.setContentInsets(top = top, bottom = bottom)
  fun setContentPadding(left: Int? = null, right: Int? = null) = coreView.setContentPadding(left = left, right = right)
  fun setKeyboardDismissMode(mode: String) = coreView.setKeyboardDismissMode(mode)
  fun setKeyboardLiftMode(mode: String) = coreView.setKeyboardLiftMode(mode)
  fun scrollToBottom() = coreView.scrollToBottom()
  fun scrollToRow(rowId: String, position: String) = coreView.scrollToRow(rowId, position)
  fun evaluateInWebView(rowId: String, script: String, onDone: (Boolean) -> Unit) =
    coreView.evaluateInWebView(rowId, script, onDone)
  fun cleanup() = coreView.cleanup()

  fun applyRowBatch(json: String, resolve: (Map<String, Any>) -> Unit, reject: (code: String, message: String) -> Unit) =
    coreView.applyRowBatch(json, resolve, reject)

  fun applyRowBatch(batch: ReadableMap, resolve: (Map<String, Any>) -> Unit, reject: (code: String, message: String) -> Unit) =
    coreView.applyRowBatchStructured(
      decodeOnWorker = { readableMapToBridgeMapBounded(batch) },
      resolve = resolve,
      reject = reject,
    )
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
