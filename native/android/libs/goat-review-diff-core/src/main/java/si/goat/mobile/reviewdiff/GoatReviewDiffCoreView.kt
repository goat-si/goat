package si.goat.mobile.reviewdiff

import android.content.Context
import android.widget.FrameLayout
import android.content.res.Configuration
import android.content.res.Resources
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.RectF
import android.text.Layout
import android.text.StaticLayout
import android.text.TextPaint
import android.text.TextUtils
import android.view.GestureDetector
import android.view.MotionEvent
import android.view.VelocityTracker
import android.view.View
import android.view.ViewGroup
import android.view.ViewConfiguration
import android.widget.OverScroller
import org.json.JSONArray
import org.json.JSONObject
import java.util.concurrent.Executors
import kotlin.math.abs
import kotlin.math.ceil
import kotlin.math.max
import kotlin.math.min

open class GoatReviewDiffCoreView(context: Context) : FrameLayout(context) {
  private val canvasView = DiffCanvasView(context)
  var onDebug: ((Map<String, Any>) -> Unit)? = null
  var onVisibleFileChange: ((Map<String, Any>) -> Unit)? = null
  var onToggleFile: ((Map<String, Any>) -> Unit)? = null
  var onToggleViewedFile: ((Map<String, Any>) -> Unit)? = null
  var onPressLine: ((Map<String, Any>) -> Unit)? = null
  var onToggleComment: ((Map<String, Any>) -> Unit)? = null
  var onPressNotice: ((Map<String, Any>) -> Unit)? = null
  private var rows: List<DiffRow> = emptyList()
  private var visibleRows: List<DiffRow> = emptyList()
  private var visibleRowIndices = IntArray(0)
  private var collapsedFileIds: Set<String> = emptySet()
  private var viewedFileIds: Set<String> = emptySet()
  private var selectedRowIds: Set<String> = emptySet()
  private var collapsedCommentIds: Set<String> = emptySet()
  private var initialRowIndex = 0
  private var pendingInitialScroll = false
  private var initialFileId: String? = null
  private var pendingScrollFileId: String? = null
  private var lastVisibleFileId: String? = null
  private var tokensResetKey = ""
  private var contentResetKey = ""
  private var contentInsetTopDp = 0f
  private var contentInsetBottomDp = 0f
  private var contentInsetTopPx = 0
  private var contentInsetBottomPx = 0
  private val styleJsonOverrides = JSONObject()
  private var rowHeightDp: Float? = null

  @Volatile private var rowsDecodeGeneration = 0
  private var tokensDecodeGeneration = 0
  private val payloadDecodeExecutor = Executors.newSingleThreadExecutor()
  private var touchSlop = ViewConfiguration.get(context).scaledTouchSlop
  private var minimumFlingVelocity = ViewConfiguration.get(context).scaledMinimumFlingVelocity
  private val verticalScroller = OverScroller(context)
  private val horizontalScroller = OverScroller(context)
  private var dragAxis: DragAxis? = null
  private var scrollEnabled = true
  private var horizontalDragTarget: HorizontalPanTarget? = null
  private var lastTouchX = 0f
  private var lastTouchY = 0f
  private var velocityTracker: VelocityTracker? = null

  init {
    canvasView.onContentHeightChanged = { height ->
      onDebug?.invoke(
        mapOf(
          "message" to "metrics",
          "contentHeight" to height / resources.displayMetrics.density
        )
      )
    }
    canvasView.onVerticalAnchorRestored = { verticalScroller.forceFinished(true) }
    canvasView.onRowTap = { row, gesture, target -> handleRowTap(row, gesture, target) }
    canvasView.onViewportSizeChanged = { applyPendingInitialScroll() }
    canvasView.onVisibleRowsChanged = { first, last ->
      if (first in visibleRowIndices.indices && last in visibleRowIndices.indices) {
        onDebug?.invoke(
          mapOf(
            "message" to "visible-range",
            "firstRowIndex" to visibleRowIndices[first],
            "lastRowIndex" to visibleRowIndices[last],
            "totalRows" to rows.size,
          ),
        )
        emitVisibleFile(first)
      }
    }

    addView(
      canvasView,
      LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT),
    )
  }

  fun setTokensResetKey(value: String) {
    if (tokensResetKey == value) return
    tokensResetKey = value
    canvasView.tokensByRowId = emptyMap()
  }

  fun setContentResetKey(value: String) {
    if (contentResetKey == value) return
    contentResetKey = value
    rowsDecodeGeneration += 1
    tokensDecodeGeneration += 1
    canvasView.setViewportEventsPaused(true)
    verticalScroller.forceFinished(true)
    horizontalScroller.forceFinished(true)
    rows = emptyList()
    visibleRows = emptyList()
    visibleRowIndices = IntArray(0)
    canvasView.rows = emptyList()
    canvasView.tokensByRowId = emptyMap()
    lastVisibleFileId = null
    pendingInitialScroll = true
    pendingScrollFileId = initialFileId
    canvasView.setVerticalOffset(0)
    canvasView.resetHorizontalOffsets()
    applyPendingInitialScroll()
  }

  fun setCollapsedFileIdsJson(value: String) {
    collapsedFileIds = parseStringSet(value)
    canvasView.collapsedFileIds = collapsedFileIds
    rebuildVisibleRows()
  }

  fun setViewedFileIdsJson(value: String) {
    viewedFileIds = parseStringSet(value)
    canvasView.viewedFileIds = viewedFileIds
  }

  fun setSelectedRowIdsJson(value: String) {
    selectedRowIds = parseStringSet(value)
    canvasView.selectedRowIds = selectedRowIds
  }

  fun setCollapsedCommentIdsJson(value: String) {
    collapsedCommentIds = parseStringSet(value)
    canvasView.collapsedCommentIds = collapsedCommentIds
    rebuildVisibleRows()
  }

  fun setAppearanceScheme(value: String) {
    canvasView.theme = DiffTheme.fallback(value)
  }

  fun setThemeJson(value: String) {
    canvasView.theme = DiffTheme.fromJson(value, canvasView.theme)
  }

  fun setStyleJson(value: String) {
    val parsed = try {
      JSONObject(value)
    } catch (_: Exception) {
      return
    }
    val keys = parsed.keys()
    while (keys.hasNext()) {
      val key = keys.next()
      styleJsonOverrides.put(key, parsed.get(key))
    }
    if (parsed.has("rowHeight")) {
      rowHeightDp = null
    }
    val density = resources.displayMetrics.density
    val scaledDensity = density * resources.configuration.fontScale
    canvasView.style = DiffStyle.fromJson(parsed, canvasView.style, density, scaledDensity)
  }

  fun setRowHeight(value: Float) {
    rowHeightDp = value
    val density = resources.displayMetrics.density
    val scaledDensity = density * resources.configuration.fontScale
    val textScale = DiffStyle.textGeometryScale(density, scaledDensity)
    canvasView.style = canvasView.style.copy(
      rowHeightPx = DiffStyle.resolveRowHeightPx(
        rawPx = value * textScale,
        codeFontSizePx = canvasView.style.codeFontSizePx,
        hunkFontSizePx = canvasView.style.hunkFontSizePx,
        density = density,
        scaledDensity = scaledDensity,
      ),
    )
  }

  fun setContentInsetTop(value: Float) {
    contentInsetTopDp = value
    contentInsetTopPx = max(0, dp(value).toInt())
    canvasView.setPadding(0, contentInsetTopPx, 0, contentInsetBottomPx)
    canvasView.setVerticalOffset(canvasView.verticalOffset())
    canvasView.invalidate()
  }

  fun setContentInsetBottom(value: Float) {
    contentInsetBottomDp = value
    contentInsetBottomPx = max(0, dp(value).toInt())
    canvasView.setPadding(0, contentInsetTopPx, 0, contentInsetBottomPx)
    canvasView.setVerticalOffset(canvasView.verticalOffset())
    canvasView.invalidate()
  }

  override fun onConfigurationChanged(newConfig: Configuration) {
    super.onConfigurationChanged(newConfig)
    val config = ViewConfiguration.get(context)
    touchSlop = config.scaledTouchSlop
    minimumFlingVelocity = config.scaledMinimumFlingVelocity
    canvasView.refreshDensity(resources, newConfig)
    contentInsetTopPx = max(0, dp(contentInsetTopDp).toInt())
    contentInsetBottomPx = max(0, dp(contentInsetBottomDp).toInt())
    canvasView.setPadding(0, contentInsetTopPx, 0, contentInsetBottomPx)
    rebuildStyle(newConfig)
    canvasView.setVerticalOffset(canvasView.verticalOffset())
  }

  private fun rebuildStyle(config: Configuration = resources.configuration) {
    val density = resources.displayMetrics.density
    val fontScale = config.fontScale.takeIf { it > 0f } ?: resources.configuration.fontScale
    val scaledDensity = density * fontScale
    var nextStyle = DiffStyle.defaults(density, scaledDensity)
    if (styleJsonOverrides.length() > 0) {
      nextStyle = DiffStyle.fromJson(styleJsonOverrides, nextStyle, density, scaledDensity)
    }
    rowHeightDp?.let {
      val textScale = DiffStyle.textGeometryScale(density, scaledDensity)
      nextStyle = nextStyle.copy(
        rowHeightPx = DiffStyle.resolveRowHeightPx(
          rawPx = it * textScale,
          codeFontSizePx = nextStyle.codeFontSizePx,
          hunkFontSizePx = nextStyle.hunkFontSizePx,
          density = density,
          scaledDensity = scaledDensity,
        ),
      )
    }
    canvasView.style = nextStyle
  }

  fun setInitialRowIndex(value: Double) {
    initialRowIndex = value.toInt()
    pendingInitialScroll = value.isFinite() && value >= 0
    canvasView.setViewportEventsPaused(true)
    applyPendingInitialScroll()
  }

  fun setInitialFileId(value: String) {
    val nextFileId = value.takeIf { it.isNotEmpty() }
    if (nextFileId == initialFileId) return
    initialFileId = nextFileId
    pendingScrollFileId = nextFileId
    canvasView.setViewportEventsPaused(true)
    applyPendingInitialScroll()
  }

  fun setRowsJson(value: String) {
    rowsDecodeGeneration += 1
    canvasView.setViewportEventsPaused(true)
    val generation = rowsDecodeGeneration
    val isCancelled = { generation != rowsDecodeGeneration || Thread.currentThread().isInterrupted }
    val prepareLayout = canvasView.prepareRows(isCancelled)
    payloadDecodeExecutor.execute {
      if (isCancelled()) return@execute
      val decodedRows = parseRows(value, isCancelled)
      if (isCancelled()) return@execute
      if (decodedRows == null) {
        post {
          if (generation != rowsDecodeGeneration) return@post
          onDebug?.invoke(mapOf("message" to "rows-decode-failed", "error" to "Invalid rows JSON"))
        }
        return@execute
      }
      val codeLayouts = prepareLayout(decodedRows)
      if (isCancelled()) return@execute
      post {
        if (generation != rowsDecodeGeneration) return@post
        canvasView.useCodeLayouts(codeLayouts)
        rows = decodedRows
        lastVisibleFileId = null
        rebuildVisibleRows()
      }
    }
  }

  fun setTokensJson(value: String) {
    tokensDecodeGeneration += 1
    val generation = tokensDecodeGeneration
    payloadDecodeExecutor.execute {
      val decodedTokens = parseTokensObject(value)
      post {
        if (generation != tokensDecodeGeneration) return@post
        canvasView.tokensByRowId = decodedTokens
      }
    }
  }

  fun setTokensPatchJson(value: String, completion: (Boolean) -> Unit) {
    val contentKey = contentResetKey
    payloadDecodeExecutor.execute {
      try {
        val payload = JSONObject(value)
        val resetKey = payload.optString("resetKey")
        val decodedTokens = parseTokensObject(
          payload.optJSONObject("tokensByRowId") ?: JSONObject(),
        )
        post {
          if (contentKey != contentResetKey ||
            (resetKey.isNotEmpty() && resetKey != tokensResetKey)
          ) {
            completion(false)
            return@post
          }
          if (decodedTokens.isNotEmpty()) {
            canvasView.tokensByRowId = canvasView.tokensByRowId + decodedTokens
          }
          completion(true)
        }
      } catch (_: Exception) {
        post { completion(false) }
      }
    }
  }

  fun cleanup() {
    payloadDecodeExecutor.shutdownNow()
  }

  fun scrollToFile(fileId: String, animated: Boolean) {
    val index = visibleRows.indexOfFirst { it.kind == "file" && it.resolvedFileId == fileId }
    if (index < 0) return
    scrollToY(canvasView.rowTop(index), animated)
  }

  fun setScrollEnabled(enabled: Boolean) {
    scrollEnabled = enabled
    if (!enabled) {
      verticalScroller.forceFinished(true)
      canvasView.setVerticalOffset(0)
    }
  }

  fun scrollToTop(animated: Boolean) {
    scrollToY(0, animated)
  }

  @Suppress("NestedBlockDepth", "ReturnCount")
  override fun onInterceptTouchEvent(event: MotionEvent): Boolean {
    when (event.actionMasked) {
      MotionEvent.ACTION_DOWN -> {
        verticalScroller.forceFinished(true)
        horizontalScroller.forceFinished(true)
        dragAxis = null
        horizontalDragTarget = canvasView.horizontalPanTarget(event.y)
        lastTouchX = event.x
        lastTouchY = event.y
        parent?.requestDisallowInterceptTouchEvent(scrollEnabled)
        return false
      }
      MotionEvent.ACTION_MOVE -> {
        if (dragAxis == null) {
          val deltaX = event.x - lastTouchX
          val deltaY = event.y - lastTouchY
          if (max(abs(deltaX), abs(deltaY)) > touchSlop) {
            dragAxis = if (abs(deltaY) >= abs(deltaX)) {
              if (scrollEnabled) DragAxis.VERTICAL else null
            } else {
              horizontalDragTarget
                ?.takeIf { canvasView.maxHorizontalOffset(it) > 0 }
                ?.let { DragAxis.HORIZONTAL }
            }
          }
        }
        if (dragAxis == DragAxis.HORIZONTAL) parent?.requestDisallowInterceptTouchEvent(true)
        return dragAxis != null
      }
      MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> return dragAxis != null
    }
    return false
  }

  override fun dispatchTouchEvent(event: MotionEvent): Boolean {
    if (event.actionMasked == MotionEvent.ACTION_DOWN) {
      velocityTracker?.recycle()
      velocityTracker = VelocityTracker.obtain()
    }
    velocityTracker?.addMovement(event)
    val handled = super.dispatchTouchEvent(event)
    if (
      (
        event.actionMasked == MotionEvent.ACTION_UP ||
          event.actionMasked == MotionEvent.ACTION_CANCEL
        ) &&
      dragAxis == null
    ) {
      velocityTracker?.recycle()
      velocityTracker = null
      horizontalDragTarget = null
      parent?.requestDisallowInterceptTouchEvent(false)
    }
    return handled
  }

  @Suppress("NestedBlockDepth")
  override fun onTouchEvent(event: MotionEvent): Boolean {
    val axis = dragAxis ?: return false
    when (event.actionMasked) {
      MotionEvent.ACTION_MOVE -> {
        val deltaX = (lastTouchX - event.x).toInt()
        val deltaY = (lastTouchY - event.y).toInt()
        if (axis == DragAxis.VERTICAL) {
          canvasView.scrollByVertical(deltaY)
        } else {
          horizontalDragTarget?.let { canvasView.scrollByHorizontal(deltaX, it) }
        }
        lastTouchX = event.x
        lastTouchY = event.y
      }
      MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
        if (event.actionMasked == MotionEvent.ACTION_UP) {
          velocityTracker?.computeCurrentVelocity(1000)
          if (axis == DragAxis.VERTICAL) {
            val velocity = -(velocityTracker?.yVelocity ?: 0f).toInt()
            if (abs(velocity) >= minimumFlingVelocity) {
              verticalScroller.fling(
                0,
                canvasView.verticalOffset(),
                0,
                velocity,
                0,
                0,
                0,
                canvasView.maxVerticalOffset(),
              )
              postInvalidateOnAnimation()
            }
          } else if (horizontalDragTarget?.kind == HorizontalPanKind.CODE) {
            val velocity = -(velocityTracker?.xVelocity ?: 0f).toInt()
            if (abs(velocity) >= minimumFlingVelocity) {
              horizontalScroller.fling(
                canvasView.horizontalOffset(),
                0,
                velocity,
                0,
                0,
                canvasView.maxHorizontalOffset(),
                0,
                0,
              )
              postInvalidateOnAnimation()
            }
          }
        }
        dragAxis = null
        horizontalDragTarget = null
        velocityTracker?.recycle()
        velocityTracker = null
        parent?.requestDisallowInterceptTouchEvent(false)
      }
    }
    return true
  }

  override fun computeScroll() {
    var animating = false
    if (verticalScroller.computeScrollOffset()) {
      canvasView.setVerticalOffset(verticalScroller.currY)
      animating = true
    }
    if (horizontalScroller.computeScrollOffset()) {
      canvasView.setHorizontalOffset(horizontalScroller.currX)
      animating = true
    }
    if (animating) {
      postInvalidateOnAnimation()
    }
  }

  private fun rebuildVisibleRows() {
    canvasView.setViewportEventsPaused(true)
    val filtered = ArrayList<DiffRow>(rows.size)
    val indices = IntArray(rows.size)
    var currentFileCollapsed = false
    rows.forEachIndexed { index, row ->
      if (row.kind == "file") {
        currentFileCollapsed = collapsedFileIds.contains(row.resolvedFileId)
      }
      if (row.kind == "file" || !currentFileCollapsed) {
        indices[filtered.size] = index
        filtered.add(row)
      }
    }
    visibleRows = filtered
    // JS selects highlights from the full payload, including collapsed rows.
    visibleRowIndices = indices.copyOf(filtered.size)
    canvasView.rows = filtered
    canvasView.viewedFileIds = viewedFileIds
    canvasView.selectedRowIds = selectedRowIds
    applyPendingInitialScroll()
  }

  private fun handleRowTap(row: DiffRow, gesture: String, target: RowTapTarget) {
    when (row.kind) {
      "file" -> {
        if (gesture != "tap") return
        if (target == RowTapTarget.VIEWED_CHECKBOX) {
          onToggleViewedFile?.invoke(mapOf("fileId" to row.resolvedFileId))
        } else {
          onToggleFile?.invoke(mapOf("fileId" to row.resolvedFileId))
        }
      }
      "comment" -> onToggleComment?.invoke(mapOf("commentId" to row.id))
      "notice" -> if (gesture == "tap" && row.actionable) {
        onPressNotice?.invoke(mapOf("rowId" to row.id, "fileId" to row.resolvedFileId))
      }
      "line" -> {
        val payload = mutableMapOf<String, Any>(
          "rowId" to row.id,
          "fileId" to row.resolvedFileId,
          "gesture" to gesture,
          "change" to row.change,
        )
        row.oldLineNumber?.let { payload["oldLineNumber"] = it }
        row.newLineNumber?.let { payload["newLineNumber"] = it }
        onPressLine?.invoke(payload)
      }
    }
  }

  @Suppress("ReturnCount")
  private fun emitVisibleFile(firstVisibleIndex: Int) {
    if (visibleRows.isEmpty()) return
    val start = firstVisibleIndex.coerceIn(0, visibleRows.lastIndex)
    val fileId = (start downTo 0)
      .asSequence()
      .map { visibleRows[it].resolvedFileId }
      .firstOrNull { it.isNotEmpty() }
      ?: return
    if (fileId == lastVisibleFileId) return
    lastVisibleFileId = fileId
    onVisibleFileChange?.invoke(mapOf("fileId" to fileId))
  }

  private fun applyPendingInitialScroll() {
    if (visibleRows.isEmpty() || canvasView.width <= 0 || canvasView.height <= 0) return
    val fileId = pendingScrollFileId
    if (fileId != null) {
      val index = visibleRows.indexOfFirst { it.kind == "file" && it.resolvedFileId == fileId }
      if (index < 0) return
      pendingScrollFileId = null
      pendingInitialScroll = false
      canvasView.setVerticalOffset(canvasView.rowTop(index))
    } else if (pendingInitialScroll) {
      pendingInitialScroll = false
      val index = initialRowIndex.coerceIn(0, visibleRows.lastIndex)
      canvasView.setVerticalOffset(canvasView.rowTop(index))
    }
    canvasView.setViewportEventsPaused(false)
  }

  private fun scrollToY(y: Int, animated: Boolean) {
    val target = y.coerceIn(0, canvasView.maxVerticalOffset())
    if (animated) {
      verticalScroller.startScroll(
        0,
        canvasView.verticalOffset(),
        0,
        target - canvasView.verticalOffset(),
        250,
      )
      postInvalidateOnAnimation()
    } else {
      verticalScroller.forceFinished(true)
      canvasView.setVerticalOffset(target)
    }
  }

  private fun dp(value: Float): Float = value * resources.displayMetrics.density

  private enum class DragAxis {
    VERTICAL,
    HORIZONTAL
  }
}

private enum class RowTapTarget {
  ROW,
  VIEWED_CHECKBOX
}

private enum class HorizontalPanKind {
  CODE,
  FILE_HEADER_PATH
}

private data class HorizontalPanTarget(
  val fileId: String,
  val kind: HorizontalPanKind
)

internal data class DiffRow(
  val kind: String,
  val id: String,
  val fileId: String,
  val filePath: String,
  val previousPath: String?,
  val changeType: String,
  val additions: Int,
  val deletions: Int,
  val text: String,
  val content: String,
  val change: String,
  val oldLineNumber: Int?,
  val newLineNumber: Int?,
  val wordDiffRanges: List<DiffWordDiffRange>,
  val commentText: String,
  val commentRangeLabel: String,
  val commentSectionTitle: String,
  /** A notice drawn in the warning colors. */
  val tone: String = "",
  /** A notice that reports taps through `onPressNotice`. */
  val actionable: Boolean = false,
  /** Where a cut line's note starts in `content`. */
  val noteStart: Int? = null
) {
  val resolvedFileId: String get() = fileId.ifEmpty { id }
  val isPlainAscii: Boolean = content.all { it in ' '..'~' }

  /** The section title JS sends, as the JS comment card shows it; English only when JS sent none. */
  val commentTitle: String get() {
    val sectionTitle = commentSectionTitle.trim()
    if (sectionTitle.isEmpty()) return "Comment on ${commentRangeLabel.ifEmpty { "line" }}"
    return if (commentRangeLabel.isEmpty()) sectionTitle else "$sectionTitle · $commentRangeLabel"
  }
}

internal data class DiffWordDiffRange(
  val start: Int,
  val end: Int
)

internal data class DiffToken(
  val content: String,
  val color: Int?,
  val fontStyle: Int
)

internal data class DiffTheme(
  val background: Int,
  val text: Int,
  val mutedText: Int,
  val headerBackground: Int,
  val border: Int,
  val hunkBackground: Int,
  val hunkText: Int,
  val addBackground: Int,
  val deleteBackground: Int,
  val addBar: Int,
  val deleteBar: Int,
  val addText: Int,
  val deleteText: Int,
  val warningText: Int,
  val warningBackground: Int
) {
  companion object {
    fun fallback(scheme: String): DiffTheme = if (scheme == "dark") {
      DiffTheme(
        background = Color.rgb(20, 22, 25),
        text = Color.rgb(236, 238, 240),
        mutedText = Color.rgb(153, 160, 170),
        headerBackground = Color.rgb(26, 29, 33),
        border = Color.rgb(52, 57, 64),
        hunkBackground = Color.rgb(7, 31, 40),
        hunkText = Color.rgb(0, 159, 255),
        addBackground = Color.rgb(13, 47, 40),
        deleteBackground = Color.rgb(57, 20, 21),
        addBar = Color.rgb(0, 202, 177),
        deleteBar = Color.rgb(255, 46, 63),
        addText = Color.rgb(94, 204, 113),
        deleteText = Color.rgb(255, 103, 98),
        warningText = Color.rgb(250, 204, 102),
        warningBackground = Color.rgb(51, 38, 13),
      )
    } else {
      DiffTheme(
        background = Color.WHITE,
        text = Color.rgb(7, 7, 7),
        mutedText = Color.rgb(102, 106, 115),
        headerBackground = Color.WHITE,
        border = Color.rgb(222, 224, 228),
        hunkBackground = Color.rgb(224, 242, 255),
        hunkText = Color.rgb(0, 130, 220),
        addBackground = Color.rgb(229, 248, 245),
        deleteBackground = Color.rgb(255, 230, 231),
        addBar = Color.rgb(0, 172, 151),
        deleteBar = Color.rgb(213, 44, 54),
        addText = Color.rgb(25, 130, 67),
        deleteText = Color.rgb(190, 38, 48),
        warningText = Color.rgb(140, 92, 0),
        warningBackground = Color.rgb(255, 245, 214),
      )
    }

    fun fromJson(value: String, fallback: DiffTheme): DiffTheme = try {
      val json = JSONObject(value)
      DiffTheme(
        background = color(json, "background", fallback.background),
        text = color(json, "text", fallback.text),
        mutedText = color(json, "mutedText", fallback.mutedText),
        headerBackground = color(json, "headerBackground", fallback.headerBackground),
        border = color(json, "border", fallback.border),
        hunkBackground = color(json, "hunkBackground", fallback.hunkBackground),
        hunkText = color(json, "hunkText", fallback.hunkText),
        addBackground = color(json, "addBackground", fallback.addBackground),
        deleteBackground = color(json, "deleteBackground", fallback.deleteBackground),
        addBar = color(json, "addBar", fallback.addBar),
        deleteBar = color(json, "deleteBar", fallback.deleteBar),
        addText = color(json, "addText", fallback.addText),
        deleteText = color(json, "deleteText", fallback.deleteText),
        warningText = color(json, "warningText", fallback.warningText),
        warningBackground = color(json, "warningBackground", fallback.warningBackground),
      )
    } catch (_: Exception) {
      fallback
    }

    private fun color(json: JSONObject, key: String, fallback: Int): Int =
      parseColor(json.optString(key), fallback)
  }
}

internal data class DiffStyle(
  val wordWrap: Boolean,
  val rowHeightPx: Float,
  val gutterWidthPx: Float,
  val codePaddingPx: Float,
  val changeBarWidthPx: Float,
  val fileHeaderHeightPx: Float,
  val fileHeaderHorizontalPaddingPx: Float,
  val codeFontSizePx: Float,
  val codeFontWeight: String,
  val lineNumberFontSizePx: Float,
  val lineNumberFontWeight: String,
  val hunkFontSizePx: Float,
  val hunkFontWeight: String,
  val fileHeaderFontSizePx: Float,
  val fileHeaderFontWeight: String,
  val fileHeaderMetaFontSizePx: Float,
  val fileHeaderMetaFontWeight: String,
  val fileHeaderSubtextFontSizePx: Float,
  val fileHeaderSubtextFontWeight: String
) {
  companion object {
    internal fun textGeometryScale(density: Float, scaledDensity: Float): Float =
      max(density, scaledDensity)

    internal fun resolveRowHeightPx(
      rawPx: Float,
      codeFontSizePx: Float,
      hunkFontSizePx: Float,
      density: Float,
      scaledDensity: Float,
    ): Float = if (scaledDensity > density) {
      max(rawPx, ceil(max(codeFontSizePx, hunkFontSizePx) * 1.45f))
    } else {
      rawPx
    }

    internal fun resolveFileHeaderHeightPx(
      rawPx: Float,
      fileHeaderFontSizePx: Float,
      fileHeaderMetaFontSizePx: Float,
      density: Float,
      scaledDensity: Float,
    ): Float = if (scaledDensity > density) {
      max(rawPx, ceil(max(fileHeaderFontSizePx, fileHeaderMetaFontSizePx) * 2.0f))
    } else {
      rawPx
    }

    fun defaults(density: Float, scaledDensity: Float = density): DiffStyle {
      val textScale = textGeometryScale(density, scaledDensity)
      val codeFontSizePx = 12f * scaledDensity
      val hunkFontSizePx = 11f * scaledDensity
      val fileHeaderFontSizePx = 11f * scaledDensity
      val fileHeaderMetaFontSizePx = 10f * scaledDensity
      return DiffStyle(
        wordWrap = false,
        rowHeightPx = resolveRowHeightPx(
          20f * textScale,
          codeFontSizePx,
          hunkFontSizePx,
          density,
          scaledDensity,
        ),
        gutterWidthPx = 72f * textScale,
        codePaddingPx = 10f * density,
        changeBarWidthPx = 3f * density,
        fileHeaderHeightPx = resolveFileHeaderHeightPx(
          44f * textScale,
          fileHeaderFontSizePx,
          fileHeaderMetaFontSizePx,
          density,
          scaledDensity,
        ),
        fileHeaderHorizontalPaddingPx = 10f * density,
        codeFontSizePx = codeFontSizePx,
        codeFontWeight = "regular",
        lineNumberFontSizePx = 10f * scaledDensity,
        lineNumberFontWeight = "regular",
        hunkFontSizePx = hunkFontSizePx,
        hunkFontWeight = "medium",
        fileHeaderFontSizePx = fileHeaderFontSizePx,
        fileHeaderFontWeight = "semibold",
        fileHeaderMetaFontSizePx = fileHeaderMetaFontSizePx,
        fileHeaderMetaFontWeight = "semibold",
        fileHeaderSubtextFontSizePx = 11f * scaledDensity,
        fileHeaderSubtextFontWeight = "medium",
      )
    }

    fun fromJson(
      value: String,
      fallback: DiffStyle,
      density: Float,
      scaledDensity: Float = density,
    ): DiffStyle = try {
      fromJson(JSONObject(value), fallback, density, scaledDensity)
    } catch (_: Exception) {
      fallback
    }

    internal fun fromJson(
      json: JSONObject,
      fallback: DiffStyle,
      density: Float,
      scaledDensity: Float = density,
    ): DiffStyle {
      val textScale = textGeometryScale(density, scaledDensity)
      val codeFontSizePx = json.floatSp("codeFontSize", fallback.codeFontSizePx, scaledDensity)
      val hunkFontSizePx = json.floatSp("hunkFontSize", fallback.hunkFontSizePx, scaledDensity)
      val fileHeaderFontSizePx = json.floatSp(
        "fileHeaderFontSize",
        fallback.fileHeaderFontSizePx,
        scaledDensity,
      )
      val fileHeaderMetaFontSizePx = json.floatSp(
        "fileHeaderMetaFontSize",
        fallback.fileHeaderMetaFontSizePx,
        scaledDensity,
      )
      return DiffStyle(
        wordWrap = json.optBoolean("wordWrap", fallback.wordWrap),
        rowHeightPx = resolveRowHeightPx(
          json.floatDp("rowHeight", fallback.rowHeightPx, textScale),
          codeFontSizePx,
          hunkFontSizePx,
          density,
          scaledDensity,
        ),
        gutterWidthPx = json.floatDp("gutterWidth", fallback.gutterWidthPx, textScale),
        codePaddingPx = json.floatDp("codePadding", fallback.codePaddingPx, density),
        changeBarWidthPx = json.floatDp("changeBarWidth", fallback.changeBarWidthPx, density),
        fileHeaderHeightPx = resolveFileHeaderHeightPx(
          json.floatDp("fileHeaderHeight", fallback.fileHeaderHeightPx, textScale),
          fileHeaderFontSizePx,
          fileHeaderMetaFontSizePx,
          density,
          scaledDensity,
        ),
        fileHeaderHorizontalPaddingPx = json.floatDp(
          "fileHeaderHorizontalPadding",
          fallback.fileHeaderHorizontalPaddingPx,
          density,
        ),
        codeFontSizePx = codeFontSizePx,
        codeFontWeight = json.optString("codeFontWeight", fallback.codeFontWeight),
        lineNumberFontSizePx = json.floatSp(
          "lineNumberFontSize",
          fallback.lineNumberFontSizePx,
          scaledDensity,
        ),
        lineNumberFontWeight = json.optString(
          "lineNumberFontWeight",
          fallback.lineNumberFontWeight,
        ),
        hunkFontSizePx = hunkFontSizePx,
        hunkFontWeight = json.optString("hunkFontWeight", fallback.hunkFontWeight),
        fileHeaderFontSizePx = fileHeaderFontSizePx,
        fileHeaderFontWeight = json.optString(
          "fileHeaderFontWeight",
          fallback.fileHeaderFontWeight,
        ),
        fileHeaderMetaFontSizePx = fileHeaderMetaFontSizePx,
        fileHeaderMetaFontWeight = json.optString(
          "fileHeaderMetaFontWeight",
          fallback.fileHeaderMetaFontWeight,
        ),
        fileHeaderSubtextFontSizePx = json.floatSp(
          "fileHeaderSubtextFontSize",
          fallback.fileHeaderSubtextFontSizePx,
          scaledDensity,
        ),
        fileHeaderSubtextFontWeight = json.optString(
          "fileHeaderSubtextFontWeight",
          fallback.fileHeaderSubtextFontWeight,
        ),
      )
    }
  }
}

private class DiffCanvasView(context: Context) : View(context) {
  var density = resources.displayMetrics.density
    private set
  var scaledDensity = density * resources.configuration.fontScale
    private set
  private val drawing = ReviewDiffCanvasDrawing(context)
  private val backgroundPaint = drawing.backgroundPaint
  private val borderPaint = drawing.borderPaint
  private val textPaint = drawing.textPaint
  private val boldTextPaint = drawing.uiPaint
  private val gestureDetector = GestureDetector(
    context,
    object : GestureDetector.SimpleOnGestureListener() {
      override fun onDown(event: MotionEvent): Boolean = true

      override fun onSingleTapUp(event: MotionEvent): Boolean {
        rowHitAt(event.y)?.let { hit ->
          val target = if (
            hit.row.kind == "file" &&
            drawing.fileHeaderCheckboxHitRect(
              hit.top,
              hit.bottom,
              width,
              style
            ).contains(event.x, event.y)
          ) {
            RowTapTarget.VIEWED_CHECKBOX
          } else {
            RowTapTarget.ROW
          }
          onRowTap?.invoke(hit.row, "tap", target)
        }
        return true
      }

      override fun onLongPress(event: MotionEvent) {
        rowHitAt(event.y)?.row
          ?.takeIf { it.kind == "line" }
          ?.let { onRowTap?.invoke(it, "longPress", RowTapTarget.ROW) }
      }
    },
  )
  private var rowOffsets = intArrayOf(0)
  private var fileHeaderIndices = intArrayOf()

  private var codeWrap = CodeWrapLayout.NONE
  private var verticalOffset = 0
  private var horizontalOffset = 0

  private var contentWidthPx = 0
  private val headerPathOffsetsByFileId = mutableMapOf<String, Int>()
  private var lastVisibleRange: Pair<Int, Int>? = null
  private var viewportEventsPaused = true
  var rows: List<DiffRow> = emptyList()
    set(value) {
      field = value
      fileHeaderIndices = indexFileHeaders(value)
      headerPathOffsetsByFileId.keys.retainAll(
        fileHeaderIndices.map { value[it].resolvedFileId }.toSet(),
      )
      rebuildOffsets(preserveAnchor = false)
    }
  var tokensByRowId: Map<String, List<DiffToken>> = emptyMap()
    set(value) {
      val previous = field
      field = value
      if (style.wordWrap) {
        // ASCII uses fixed-pitch geometry. Native layouts also carry their painted spans.
        if (codeWrap.needsTokenLayout(previous, value)) {
          rebuildOffsets()
        }
      } else if (drawing.tokensChangeWidth(previous, value, style)) {
        contentWidthPx = drawing.contentWidth(rows, value, style)
        setHorizontalOffset(horizontalOffset)
      }
      invalidate()
    }
  var viewedFileIds: Set<String> = emptySet()
    set(value) {
      field = value
      invalidate()
    }
  var collapsedFileIds: Set<String> = emptySet()
    set(value) {
      field = value
      invalidate()
    }
  var collapsedCommentIds: Set<String> = emptySet()
    set(value) {
      field = value
      rebuildOffsets()
    }
  var selectedRowIds: Set<String> = emptySet()
    set(value) {
      field = value
      invalidate()
    }
  var theme: DiffTheme = DiffTheme.fallback("light")
    set(value) {
      field = value
      drawing.theme = value
      if (style.wordWrap) rebuildOffsets()
      invalidate()
    }
  var style: DiffStyle = DiffStyle.defaults(density, scaledDensity)
    set(value) {
      field = value
      rebuildOffsets()
    }
  var onRowTap: ((DiffRow, String, RowTapTarget) -> Unit)? = null
  var onVisibleRowsChanged: ((Int, Int) -> Unit)? = null
  var onContentHeightChanged: ((Int) -> Unit)? = null
  var onVerticalAnchorRestored: (() -> Unit)? = null
  var onViewportSizeChanged: (() -> Unit)? = null

  fun refreshDensity(resources: Resources, config: Configuration = resources.configuration): Boolean {
    val nextDensity = resources.displayMetrics.density
    val fontScale = config.fontScale.takeIf { it > 0f } ?: resources.configuration.fontScale
    val nextScaledDensity = nextDensity * fontScale
    drawing.refreshDensity(resources)
    if (nextDensity == density && nextScaledDensity == scaledDensity) return false
    density = nextDensity
    scaledDensity = nextScaledDensity
    return true
  }

  override fun onConfigurationChanged(newConfig: Configuration) {
    super.onConfigurationChanged(newConfig)
    if (refreshDensity(resources, newConfig)) {
      rebuildOffsets()
    }
  }

  fun prepareRows(isCancelled: () -> Boolean = { false }) =
    drawing.prepareRows(tokensByRowId, style, width, isCancelled)
  fun useCodeLayouts(layouts: CodeLayoutCache) {
    drawing.codeLayouts = layouts
  }

  override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
    setMeasuredDimension(
      MeasureSpec.getSize(widthMeasureSpec),
      MeasureSpec.getSize(heightMeasureSpec),
    )
  }

  override fun onSizeChanged(width: Int, height: Int, oldWidth: Int, oldHeight: Int) {
    super.onSizeChanged(width, height, oldWidth, oldHeight)
    if (style.wordWrap && width != oldWidth) layoutRows()
    onViewportSizeChanged?.invoke()
    setVerticalOffset(verticalOffset)
    setHorizontalOffset(horizontalOffset)
    clampHeaderPathOffsets()
  }

  override fun onDraw(canvas: Canvas) {
    super.onDraw(canvas)
    canvas.drawColor(theme.background)
    if (rows.isEmpty()) return
    val topInset = paddingTop
    val first = rowIndexAt(max(0, verticalOffset + canvas.clipBounds.top - topInset))
    val last = rowIndexAt(
      min(max(0, rowOffsets.last() - 1), verticalOffset + canvas.clipBounds.bottom - topInset),
    ).coerceAtLeast(first)
    for (index in first..last.coerceAtMost(rows.lastIndex)) {
      drawRow(
        canvas,
        rows[index],
        topInset + rowOffsets[index] - verticalOffset,
        topInset + rowOffsets[index + 1] - verticalOffset,
      )
    }
    drawStickyFileHeader(canvas, firstVisibleRow())
    drawHorizontalScrollIndicator(canvas)
    emitVisibleRange()
  }

  override fun onTouchEvent(event: MotionEvent): Boolean = gestureDetector.onTouchEvent(event)

  fun rowTop(index: Int): Int = rowOffsets[index.coerceIn(0, max(0, rowOffsets.size - 2))]

  fun setVerticalOffset(value: Int) {
    val maxOffset = maxVerticalOffset()
    val nextOffset = value.coerceIn(0, maxOffset)
    if (verticalOffset == nextOffset) return
    verticalOffset = nextOffset
    invalidate()
    emitVisibleRange()
  }

  fun scrollByVertical(delta: Int) {
    setVerticalOffset(verticalOffset + delta)
  }

  fun verticalOffset(): Int = verticalOffset

  fun maxVerticalOffset(): Int =
    max(0, paddingTop + (rowOffsets.lastOrNull() ?: 0) + paddingBottom - height)

  fun setHorizontalOffset(value: Int) {
    val nextOffset = value.coerceIn(0, maxHorizontalOffset())
    if (horizontalOffset == nextOffset) return
    horizontalOffset = nextOffset
    invalidate()
  }

  fun scrollByHorizontal(delta: Int, target: HorizontalPanTarget) {
    if (target.kind == HorizontalPanKind.FILE_HEADER_PATH) {
      setHeaderPathOffset(
        target.fileId,
        (headerPathOffsetsByFileId[target.fileId] ?: 0) + delta,
      )
    } else {
      setHorizontalOffset(horizontalOffset + delta)
    }
  }

  fun horizontalOffset(): Int = horizontalOffset

  fun maxHorizontalOffset(): Int =
    if (codeWrap.enabled) 0 else max(0, contentWidthPx - width)

  fun maxHorizontalOffset(target: HorizontalPanTarget): Int =
    if (target.kind == HorizontalPanKind.FILE_HEADER_PATH) {
      maxHeaderPathOffset(target.fileId)
    } else {
      maxHorizontalOffset()
    }

  fun horizontalPanTarget(y: Float): HorizontalPanTarget? {
    val row = rowHitAt(y)?.row ?: return null
    return HorizontalPanTarget(
      fileId = row.resolvedFileId,
      kind = if (row.kind == "file") HorizontalPanKind.FILE_HEADER_PATH else HorizontalPanKind.CODE,
    )
  }

  fun resetHorizontalOffsets() {
    setHorizontalOffset(0)
    if (headerPathOffsetsByFileId.isNotEmpty()) {
      headerPathOffsetsByFileId.clear()
      invalidate()
    }
  }

  private fun rebuildOffsets(preserveAnchor: Boolean = true) {
    layoutRows(preserveAnchor)
    requestLayout()
    invalidate()
  }

  private fun layoutRows(preserveAnchor: Boolean = true) {
    // Rows are unchanged here; their old offsets still identify the viewport's code row.
    val anchorIndex = if (preserveAnchor && rows.isNotEmpty()) rowIndexAt(verticalOffset) else null
    val intraRowOffset = anchorIndex?.let { verticalOffset - rowOffsets[it] } ?: 0
    contentWidthPx = drawing.contentWidth(rows, tokensByRowId, style)
    codeWrap = drawing.codeWrapLayout(rows, tokensByRowId, style, width)
    rowOffsets = IntArray(rows.size + 1)
    rows.forEachIndexed { index, row ->
      rowOffsets[index + 1] = rowOffsets[index] + rowHeight(row)
    }
    val targetOffset = anchorIndex?.let {
      rowOffsets[it] + intraRowOffset.coerceIn(0, max(0, rowOffsets[it + 1] - rowOffsets[it] - 1))
    } ?: verticalOffset
    if (targetOffset != verticalOffset) onVerticalAnchorRestored?.invoke()
    setVerticalOffset(targetOffset)
    setHorizontalOffset(horizontalOffset)
    clampHeaderPathOffsets()
    onContentHeightChanged?.invoke(rowOffsets.last())
  }

  private fun rowHeight(row: DiffRow): Int {
    val textScale = DiffStyle.textGeometryScale(density, scaledDensity)
    return when (row.kind) {
      "file" -> style.fileHeaderHeightPx.toInt()
      "notice" -> max((style.rowHeightPx * 2f).toInt(), (44 * textScale).toInt())
      "comment" -> if (collapsedCommentIds.contains(row.id)) {
        (44 * textScale).toInt()
      } else {
        (124 * textScale).toInt()
      }
      "line" -> codeWrap.rowHeight(row, style.rowHeightPx.toInt())
      else -> style.rowHeightPx.toInt()
    }.coerceAtLeast(1)
  }

  private fun rowIndexAt(y: Int): Int = rowIndexAtOffset(y, rowOffsets, rows.size)

  private fun rowHitAt(y: Float): RowHit? {
    stickyFileHeader(firstVisibleRow())?.let { sticky ->
      val naturalTop = paddingTop + rowOffsets[sticky.index] - verticalOffset
      if (
        naturalTop < sticky.top &&
        y >= max(paddingTop, sticky.top).toFloat() &&
        y < sticky.bottom.toFloat()
      ) {
        return rows.getOrNull(sticky.index)?.let { RowHit(it, sticky.top, sticky.bottom) }
      }
    }
    val contentY = verticalOffset + y.toInt() - paddingTop
    val index = rowIndexAt(contentY)
    return rows.getOrNull(index)?.takeIf { contentY in 0 until rowOffsets.last() }?.let {
      RowHit(
        row = it,
        top = paddingTop + rowOffsets[index] - verticalOffset,
        bottom = paddingTop + rowOffsets[index + 1] - verticalOffset,
      )
    }
  }

  private fun firstVisibleRow(): Int = rowIndexAt(max(0, verticalOffset))

  fun setViewportEventsPaused(paused: Boolean) {
    viewportEventsPaused = paused
    if (paused) lastVisibleRange = null else emitVisibleRange()
  }

  private fun emitVisibleRange() {
    if (viewportEventsPaused || rows.isEmpty()) return
    if (width <= 0 || height <= 0) return
    val first = rowIndexAt(max(0, verticalOffset - paddingTop))
    val last = rowIndexAt(max(0, verticalOffset + max(1, height) - paddingTop))
    val range = first to last
    if (range != lastVisibleRange) {
      lastVisibleRange = range
      onVisibleRowsChanged?.invoke(first, last)
    }
  }

  private fun drawRow(canvas: Canvas, row: DiffRow, top: Int, bottom: Int) {
    when (row.kind) {
      "file" -> drawFileRow(canvas, row, top, bottom)
      "hunk" -> drawHunkRow(canvas, row, top, bottom)
      "notice" -> drawNoticeRow(canvas, row, top, bottom)
      "comment" -> drawCommentRow(canvas, row, top, bottom)
      else -> drawLineRow(canvas, row, top, bottom)
    }
  }

  private fun drawFileRow(canvas: Canvas, row: DiffRow, top: Int, bottom: Int) {
    fill(canvas, theme.headerBackground, 0f, top.toFloat(), width.toFloat(), bottom.toFloat())

    val chevronRect = drawing.fileHeaderChevronRect(top, bottom, style)
    val iconRect = drawing.fileHeaderIconRect(top, bottom, style)
    val checkboxRect = drawing.fileHeaderCheckboxRect(top, bottom, width, style)
    drawing.drawDisclosureChevron(
      canvas,
      chevronRect,
      theme.mutedText,
      collapsed = collapsedFileIds.contains(row.resolvedFileId),
    )
    drawing.drawFileIcon(canvas, iconRect, row.changeType)
    drawing.drawViewedCheckbox(
      canvas,
      checkboxRect,
      viewedFileIds.contains(row.resolvedFileId),
    )

    drawing.configureUiPaint(
      paint = boldTextPaint,
      color = theme.deleteText,
      size = style.fileHeaderMetaFontSizePx,
      weight = style.fileHeaderMetaFontWeight,
    )
    val deleteText = "-${row.deletions}"
    val deleteWidth = boldTextPaint.measureText(deleteText)
    val addText = "+${row.additions}"
    val addWidth = boldTextPaint.measureText(addText)
    val countGap = 4f * density
    val countsX = checkboxRect.left - 10f * density - deleteWidth - countGap - addWidth
    val baseline = centeredBaseline(top, bottom, boldTextPaint)
    canvas.drawText(deleteText, countsX, baseline, boldTextPaint)
    boldTextPaint.color = theme.addText
    canvas.drawText(addText, countsX + deleteWidth + countGap, baseline, boldTextPaint)

    val pathLayout = fileHeaderPathLayout(row, top, bottom, iconRect, countsX)
    val maxPathOffset = maxHeaderPathOffset(pathLayout)
    val pathOffset = (headerPathOffsetsByFileId[row.resolvedFileId] ?: 0)
      .coerceIn(0, maxPathOffset)
    canvas.save()
    canvas.clipRect(pathLayout.rect)
    canvas.drawText(
      pathLayout.displayPath,
      pathLayout.rect.left - pathOffset,
      centeredBaseline(top, bottom, boldTextPaint),
      boldTextPaint,
    )
    canvas.restore()
    drawing.drawFileHeaderPathScrollFades(
      canvas,
      pathLayout.rect,
      pathOffset,
      maxPathOffset,
    )
    drawBottomBorder(canvas, bottom)
  }

  private fun fileHeaderPathLayout(
    row: DiffRow,
    top: Int,
    bottom: Int,
    iconRect: RectF,
    countsX: Float
  ): FileHeaderPathLayout {
    drawing.configureUiPaint(
      paint = boldTextPaint,
      color = theme.text,
      size = style.fileHeaderFontSizePx,
      weight = style.fileHeaderFontWeight,
    )
    val pathX = iconRect.right + 10f * density
    val pathWidth = max(24f * density, countsX - pathX - 12f * density)
    val centerY = (top + bottom) / 2f
    val displayPath = if (
      !row.previousPath.isNullOrEmpty() && row.previousPath != row.filePath
    ) {
      "${row.previousPath} -> ${row.filePath}"
    } else {
      row.filePath
    }
    return FileHeaderPathLayout(
      displayPath = displayPath,
      rect = RectF(pathX, top.toFloat(), pathX + pathWidth, bottom.toFloat()),
    )
  }

  private fun maxHeaderPathOffset(fileId: String): Int {
    val row = rows.firstOrNull { it.kind == "file" && it.resolvedFileId == fileId } ?: return 0
    val top = 0
    val bottom = rowHeight(row)
    val iconRect = drawing.fileHeaderIconRect(top, bottom, style)
    val checkboxRect = drawing.fileHeaderCheckboxRect(top, bottom, width, style)
    drawing.configureUiPaint(
      paint = boldTextPaint,
      color = theme.deleteText,
      size = style.fileHeaderMetaFontSizePx,
      weight = style.fileHeaderMetaFontWeight,
    )
    val countsX = checkboxRect.left - 10f * density -
      boldTextPaint.measureText("-${row.deletions}") - 4f * density -
      boldTextPaint.measureText("+${row.additions}")
    return maxHeaderPathOffset(fileHeaderPathLayout(row, top, bottom, iconRect, countsX))
  }

  private fun maxHeaderPathOffset(layout: FileHeaderPathLayout): Int = max(
    0,
    ceil(boldTextPaint.measureText(layout.displayPath) - layout.rect.width()).toInt(),
  )

  private fun setHeaderPathOffset(fileId: String, value: Int) {
    val nextOffset = value.coerceIn(0, maxHeaderPathOffset(fileId))
    if ((headerPathOffsetsByFileId[fileId] ?: 0) == nextOffset) return
    headerPathOffsetsByFileId[fileId] = nextOffset
    invalidate()
  }

  private fun clampHeaderPathOffsets() {
    headerPathOffsetsByFileId.keys.toList().forEach { fileId ->
      val nextOffset = (headerPathOffsetsByFileId[fileId] ?: 0)
        .coerceIn(0, maxHeaderPathOffset(fileId))
      if (nextOffset == 0) {
        headerPathOffsetsByFileId.remove(fileId)
      } else {
        headerPathOffsetsByFileId[fileId] = nextOffset
      }
    }
  }

  private fun drawHunkRow(canvas: Canvas, row: DiffRow, top: Int, bottom: Int) {
    fill(canvas, theme.hunkBackground, 0f, top.toFloat(), width.toFloat(), bottom.toFloat())
    drawing.configureMonospacePaint(
      color = theme.hunkText,
      size = style.hunkFontSizePx,
      weight = style.hunkFontWeight,
    )
    drawScrollableCode(canvas, top, bottom) { codeX ->
      canvas.drawText(
        row.text.ifEmpty { row.content },
        codeX,
        centeredBaseline(top, bottom, textPaint),
        textPaint,
      )
    }
  }

  private fun drawNoticeRow(canvas: Canvas, row: DiffRow, top: Int, bottom: Int) {
    fill(canvas, drawing.noticeFill(row), 0f, top.toFloat(), width.toFloat(), bottom.toFloat())
    val iconSize = 16f * density
    val iconRect = RectF(
      style.fileHeaderHorizontalPaddingPx + 2f * density,
      (top + bottom - iconSize) / 2f,
      style.fileHeaderHorizontalPaddingPx + 2f * density + iconSize,
      (top + bottom + iconSize) / 2f,
    )
    drawing.drawNoticeIcon(canvas, iconRect, drawing.noticeColor(row))
    drawing.configureUiPaint(
      paint = textPaint,
      color = drawing.noticeColor(row),
      size = style.fileHeaderSubtextFontSizePx,
      weight = style.fileHeaderSubtextFontWeight,
    )
    val textX = iconRect.right + 10f * density
    canvas.drawText(
      ellipsize(row.text, textPaint, width - textX - style.fileHeaderHorizontalPaddingPx),
      textX,
      centeredBaseline(top, bottom, textPaint),
      textPaint,
    )
    drawBottomBorder(canvas, bottom)
  }

  private fun drawCommentRow(canvas: Canvas, row: DiffRow, top: Int, bottom: Int) {
    fill(canvas, theme.background, 0f, top.toFloat(), width.toFloat(), bottom.toFloat())
    val cardRect = RectF(
      8f * density,
      top + 5f * density,
      width - 8f * density,
      bottom - 5f * density,
    )
    backgroundPaint.color = theme.headerBackground
    canvas.drawRoundRect(cardRect, 10f * density, 10f * density, backgroundPaint)
    borderPaint.style = Paint.Style.STROKE
    borderPaint.color = withAlpha(theme.border, 217)
    borderPaint.strokeWidth = density
    canvas.drawRoundRect(cardRect, 10f * density, 10f * density, borderPaint)
    borderPaint.style = Paint.Style.FILL

    val textScale = DiffStyle.textGeometryScale(density, scaledDensity)
    val collapsed = collapsedCommentIds.contains(row.id)
    val headerRowHeight = 34f * textScale
    val chevronSize = 16f * density
    val chevronTop = cardRect.top + (headerRowHeight - chevronSize) / 2f
    val chevronRect = RectF(
      cardRect.left + 10f * density,
      chevronTop,
      cardRect.left + 10f * density + chevronSize,
      chevronTop + chevronSize,
    )
    drawing.drawDisclosureChevron(canvas, chevronRect, theme.mutedText, collapsed)
    drawing.configureUiPaint(
      paint = textPaint,
      color = theme.mutedText,
      size = style.fileHeaderSubtextFontSizePx,
      weight = style.fileHeaderSubtextFontWeight,
    )
    canvas.drawText(
      ellipsize(row.commentTitle, textPaint, cardRect.right - chevronRect.right - 20f * density),
      chevronRect.right + 10f * density,
      centeredBaseline(cardRect.top.toInt(), (cardRect.top + headerRowHeight).toInt(), textPaint),
      textPaint,
    )
    if (!collapsed) {
      textPaint.color = theme.text
      val bodyX = cardRect.left + 18f * density
      val bodyWidth = max(1, (cardRect.right - bodyX - 18f * density).toInt())
      val bodyText = row.commentText.ifEmpty { "Comment" }
      val bodyLayout = StaticLayout.Builder.obtain(
        bodyText,
        0,
        bodyText.length,
        TextPaint(textPaint),
        bodyWidth,
      )
        .setAlignment(Layout.Alignment.ALIGN_NORMAL)
        .setIncludePad(false)
        .setMaxLines(4)
        .setEllipsize(TextUtils.TruncateAt.END)
        .build()
      val bodyTop = cardRect.top + headerRowHeight + 2f * density
      canvas.save()
      canvas.clipRect(bodyX, bodyTop, cardRect.right - 12f * density, cardRect.bottom - 8f * density)
      canvas.translate(bodyX, bodyTop + 2f * density)
      bodyLayout.draw(canvas)
      canvas.restore()
    }
  }

  @Suppress("CyclomaticComplexMethod")
  private fun drawLineRow(canvas: Canvas, row: DiffRow, top: Int, bottom: Int) {
    val background = when (row.change) {
      "add" -> theme.addBackground
      "delete" -> theme.deleteBackground
      else -> theme.background
    }
    fill(canvas, background, 0f, top.toFloat(), width.toFloat(), bottom.toFloat())
    if (style.changeBarWidthPx > 0) {
      when (row.change) {
        "add" -> fill(
          canvas,
          theme.addBar,
          0f,
          top.toFloat(),
          style.changeBarWidthPx,
          bottom.toFloat()
        )
        "delete" -> drawing.drawDeleteStripes(
          canvas,
          top,
          bottom,
          style.changeBarWidthPx,
          theme.deleteBar,
        )
      }
    }
    val selected = selectedRowIds.contains(row.id)
    if (selected) {
      // Source files hide the change bar (width 0); the selection marker still needs to show.
      fill(
        canvas,
        withAlpha(theme.hunkText, 242),
        0f,
        top.toFloat(),
        maxOf(style.changeBarWidthPx, 4f * density),
        bottom.toFloat()
      )
    }

    // Wrapped rows keep the line number and first code line in the first row-height band.
    val lines = codeWrap.lines(row)
    val firstLineBottom = top + lines.firstHeight(style.rowHeightPx.toInt())
    drawScrollableCode(canvas, top, bottom) { codeX ->
      drawing.configureCodePaint(theme.text, 0, style)
      val baseline = lines.baseline(top, firstLineBottom, textPaint)
      val tokens = tokensByRowId[row.id]
      drawing.drawWordDiffRanges(canvas, row, tokens, codeX, top, firstLineBottom, lines, style)
      drawing.drawCode(canvas, row, tokens, codeX, baseline, style, lines)
    }

    drawLineNumber(canvas, row, top, firstLineBottom)
  }

  private fun drawLineNumber(canvas: Canvas, row: DiffRow, top: Int, bottom: Int) {
    val lineNumber = row.newLineNumber ?: row.oldLineNumber ?: return
    drawing.configureMonospacePaint(
      color = drawing.lineNumberColor(row.change),
      size = style.lineNumberFontSizePx,
      weight = style.lineNumberFontWeight,
    )
    textPaint.textAlign = Paint.Align.RIGHT
    canvas.drawText(
      lineNumber.toString(),
      style.changeBarWidthPx + style.gutterWidthPx - style.codePaddingPx,
      centeredBaseline(top, bottom, textPaint),
      textPaint,
    )
    textPaint.textAlign = Paint.Align.LEFT
  }

  private fun drawScrollableCode(
    canvas: Canvas,
    top: Int,
    bottom: Int,
    draw: (Float) -> Unit
  ) {
    val gutterEnd = style.changeBarWidthPx + style.gutterWidthPx
    canvas.save()
    canvas.clipRect(gutterEnd, top.toFloat(), width.toFloat(), bottom.toFloat())
    draw(gutterEnd + style.codePaddingPx - horizontalOffset)
    canvas.restore()
  }

  private fun drawStickyFileHeader(canvas: Canvas, firstVisibleIndex: Int) {
    val sticky = stickyFileHeader(firstVisibleIndex) ?: return
    val naturalTop = paddingTop + rowOffsets[sticky.index] - verticalOffset
    if (naturalTop >= sticky.top) return
    drawFileRow(canvas, rows[sticky.index], sticky.top, sticky.bottom)
  }

  @Suppress("ReturnCount")
  private fun stickyFileHeader(firstVisibleIndex: Int): StickyFileHeader? {
    if (rows.isEmpty()) return null
    val rowIndex = firstVisibleIndex.coerceIn(0, rows.lastIndex)
    val found = fileHeaderIndices.binarySearch(rowIndex)
    val slot = if (found >= 0) found else -found - 2
    if (slot < 0) return null
    val fileIndex = fileHeaderIndices[slot]
    val headerHeight = rowHeight(rows[fileIndex])
    val nextFileIndex = fileHeaderIndices.getOrNull(slot + 1)
    val pinTop = paddingTop
    val top = nextFileIndex
      ?.let { min(pinTop, paddingTop + rowOffsets[it] - verticalOffset - headerHeight) }
      ?: pinTop
    return StickyFileHeader(fileIndex, top, top + headerHeight)
  }

  private fun drawHorizontalScrollIndicator(canvas: Canvas) {
    val maxOffset = maxHorizontalOffset()
    if (maxOffset <= 0 || width <= 0) return
    val trackWidth = width.toFloat()
    val thumbWidth = max(24f * density, trackWidth * trackWidth / contentWidthPx)
    val thumbTravel = trackWidth - thumbWidth
    val left = thumbTravel * horizontalOffset / maxOffset
    val bottom = (height - paddingBottom).toFloat().coerceAtLeast(2f * density)
    fill(
      canvas,
      withAlpha(theme.mutedText, 110),
      left,
      bottom - 2f * density,
      left + thumbWidth,
      bottom,
    )
  }

  @Suppress("LongParameterList")
  private fun fill(
    canvas: Canvas,
    color: Int,
    left: Float,
    top: Float,
    right: Float,
    bottom: Float
  ) {
    backgroundPaint.color = color
    canvas.drawRect(left, top, right, bottom, backgroundPaint)
  }

  private fun drawBottomBorder(canvas: Canvas, bottom: Int) {
    borderPaint.color = theme.border
    borderPaint.strokeWidth = density
    canvas.drawLine(0f, bottom - density / 2f, width.toFloat(), bottom - density / 2f, borderPaint)
  }

  private data class StickyFileHeader(
    val index: Int,
    val top: Int,
    val bottom: Int
  )

  private data class RowHit(
    val row: DiffRow,
    val top: Int,
    val bottom: Int
  )

  private data class FileHeaderPathLayout(
    val displayPath: String,
    val rect: RectF
  )
}

private fun centeredBaseline(top: Int, bottom: Int, paint: Paint): Float {
  val metrics = paint.fontMetrics
  return (top + bottom) / 2f - (metrics.ascent + metrics.descent) / 2f
}

// A single-line preview never shows this many characters, so longer text is cut before measuring.
private const val ELLIPSIZE_MAX_CHARS = 500

private fun ellipsize(value: String, paint: Paint, width: Float): String {
  val truncated = value.length > ELLIPSIZE_MAX_CHARS
  val capEnd = surrogateSafeEnd(value, ELLIPSIZE_MAX_CHARS)
  val text = if (truncated) value.substring(0, capEnd) else value
  if (!truncated && paint.measureText(text) <= width) return value
  val suffix = "..."
  val available = max(0f, width - paint.measureText(suffix))
  val end = surrogateSafeEnd(text, paint.breakText(text, true, available, null))
  return text.substring(0, end) + suffix
}

private fun surrogateSafeEnd(value: String, end: Int): Int {
  val splitsPair = end in 1 until value.length &&
    Character.isSurrogatePair(value[end - 1], value[end])
  return if (splitsPair) end - 1 else end
}

private fun indexFileHeaders(rows: List<DiffRow>): IntArray {
  val headers = ArrayList<Int>()
  rows.forEachIndexed { index, row ->
    if (row.kind == "file") headers.add(index)
  }
  return headers.toIntArray()
}

private fun withAlpha(color: Int, alpha: Int): Int =
  Color.argb(alpha, Color.red(color), Color.green(color), Color.blue(color))

internal fun parseRows(value: String): List<DiffRow>? = parseRows(value) { false }

private fun parseRows(value: String, isCancelled: () -> Boolean): List<DiffRow>? {
  return try {
    val array = JSONArray(value)
    List(array.length()) { index ->
      if (isCancelled()) return emptyList()
      val row = array.getJSONObject(index)
      DiffRow(
        kind = row.optString("kind"),
        id = row.optString("id"),
        fileId = row.optString("fileId"),
        filePath = row.optString("filePath"),
        previousPath = row.optNullableString("previousPath"),
        changeType = row.optString("changeType"),
        additions = row.optInt("additions"),
        deletions = row.optInt("deletions"),
        text = row.optString("text"),
        content = row.optString("content"),
        change = row.optString("change", "context"),
        oldLineNumber = row.optNullableInt("oldLineNumber"),
        newLineNumber = row.optNullableInt("newLineNumber"),
        wordDiffRanges = row.optJSONArray("wordDiffRanges")?.let(::parseWordDiffRanges).orEmpty(),
        commentText = row.optString("commentText"),
        commentRangeLabel = row.optString("commentRangeLabel"),
        commentSectionTitle = row.optString("commentSectionTitle"),
        tone = row.optString("tone"),
        actionable = row.optBoolean("actionable"),
        noteStart = row.optNullableInt("noteStart"),
      )
    }
  } catch (_: Exception) {
    null
  }
}

private fun parseWordDiffRanges(value: JSONArray): List<DiffWordDiffRange> = buildList {
  for (index in 0 until value.length()) {
    val range = value.optJSONObject(index) ?: continue
    val start = range.optInt("start", -1)
    val end = range.optInt("end", -1)
    if (start >= 0 && end > start) {
      add(DiffWordDiffRange(start = start, end = end))
    }
  }
}

private fun parseTokensObject(value: String): Map<String, List<DiffToken>> = try {
  parseTokensObject(JSONObject(value))
} catch (_: Exception) {
  emptyMap()
}

private fun parseTokensObject(value: JSONObject): Map<String, List<DiffToken>> {
  val result = LinkedHashMap<String, List<DiffToken>>()
  val keys = value.keys()
  while (keys.hasNext()) {
    val rowId = keys.next()
    val array = value.optJSONArray(rowId) ?: continue
    result[rowId] = List(array.length()) { index ->
      val token = array.getJSONObject(index)
      DiffToken(
        content = token.optString("content"),
        color = token.optNullableString("color")?.let(::parseColorOrNull),
        fontStyle = token.optInt("fontStyle"),
      )
    }
  }
  return result
}

private fun parseStringSet(value: String): Set<String> = try {
  val array = JSONArray(value)
  buildSet {
    for (index in 0 until array.length()) add(array.getString(index))
  }
} catch (_: Exception) {
  emptySet()
}

internal fun parseColor(value: String, fallback: Int): Int =
  parseColorOrNull(value) ?: fallback

internal fun parseColorOrNull(value: String): Int? = try {
  // React Native and CSS hex colors put alpha last (#RRGGBBAA); Android expects #AARRGGBB.
  val normalized = if (value.length == 9 && value.startsWith("#")) {
    "#${value.takeLast(2)}${value.substring(1, 7)}"
  } else {
    value
  }
  Color.parseColor(normalized)
} catch (_: Exception) {
  null
}

private fun JSONObject.optNullableString(key: String): String? =
  if (isNull(key)) null else optString(key).takeIf { it.isNotEmpty() }

private fun JSONObject.optNullableInt(key: String): Int? =
  if (isNull(key) || !has(key)) null else optInt(key)

private fun JSONObject.floatDp(key: String, fallbackPx: Float, density: Float): Float =
  if (has(key)) optDouble(key).toFloat() * density else fallbackPx

private fun JSONObject.floatSp(key: String, fallbackPx: Float, scaledDensity: Float): Float =
  if (has(key)) optDouble(key).toFloat() * scaledDensity else fallbackPx

@Suppress("ReturnCount")
private fun rowIndexAtOffset(y: Int, rowOffsets: IntArray, rowCount: Int): Int {
  if (rowCount == 0) return 0
  var low = 0
  var high = rowCount - 1
  while (low <= high) {
    val middle = (low + high) ushr 1
    when {
      y < rowOffsets[middle] -> high = middle - 1
      y >= rowOffsets[middle + 1] -> low = middle + 1
      else -> return middle
    }
  }
  return low.coerceIn(0, rowCount - 1)
}
