package expo.modules.goatbotroster

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Canvas
import android.graphics.Rect
import android.graphics.Typeface
import android.os.Build
import android.os.Process
import android.os.SystemClock
import android.text.TextUtils
import android.util.Log
import android.util.TypedValue
import android.view.Choreographer
import android.view.Gravity
import android.view.View
import android.widget.TextView
import expo.modules.kotlin.AppContext
import expo.modules.kotlin.viewevent.EventDispatcher
import expo.modules.kotlin.views.ExpoView
import kotlin.math.abs
import kotlin.math.ceil
import kotlin.math.max
import kotlin.math.min

private const val TAG = "GoatBotRoster"

/** A pinned face: the open button (face, name, the only bot's status), and an Unpin pill for members. */
internal class RosterTile(context: Context, loader: RosterImageLoader) {
  val button = RosterControl(context)
  val avatar = RosterAvatarView(context, loader)
  val name = rosterLabel(context)
  val subtitle = rosterLabel(context)
  val unpin = RosterControl(context)
  val unpinIcon = RosterIconView(context)
  val unpinText = rosterLabel(context)
}

/** A listed bot: the open button (face, name, status line or chip, chevron) and its Pin button. */
internal class RosterRow(context: Context, loader: RosterImageLoader) {
  val button = RosterControl(context)
  val avatar = RosterAvatarView(context, loader)
  val name = rosterLabel(context)
  val subtitle = rosterLabel(context)
  val chip = RosterControl(context).apply {
    isClickable = false
    isFocusable = false
    importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
  }
  val chipDot = RosterControl(context).apply {
    isClickable = false
    isFocusable = false
    importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
  }
  val chipText = rosterLabel(context)
  val chevron = RosterIconView(context)
  val pin = RosterControl(context)
  val pinIcon = RosterIconView(context)
}

internal fun rosterLabel(context: Context) = TextView(context).apply {
  includeFontPadding = false
  isSingleLine = true
  maxLines = 1
  ellipsize = TextUtils.TruncateAt.END
  importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
  gravity = Gravity.CENTER_VERTICAL
}

/** Tabler chevron-right (AppSymbol "chevron.right" on Android). */
private val CHEVRON = listOfNotNull(RosterSvgPath.parse("M9 6l6 6l-6 6"))

/**
 * The Bot Home pinned grid and bot rows, drawn natively from the model React Native sends. It lays itself out
 * for its width and React Native's font scale, gives its height to Yoga (setStyleSize, in dp), reports taps
 * with the model's epoch, and stamps the first frame that shows a populated roster.
 */
@SuppressLint("ViewConstructor")
open class GoatBotRosterView(context: Context, appContext: AppContext) : ExpoView(context, appContext) {
  override val shouldUseAndroidLayout = true

  private val onRosterAction by EventDispatcher()
  private val onFirstPopulatedDisplay by EventDispatcher()
  private val onUnsupported by EventDispatcher()

  private val density = resources.displayMetrics.density
  private val loader = RosterImageLoader.forContext(context)
  var model: RosterModelData? = null
    private set
  private var lastJson: String? = null
  private var failed = false
  internal val tiles = LinkedHashMap<String, RosterTile>()
  internal val rows = LinkedHashMap<String, RosterRow>()
  internal val header = rosterLabel(context).apply { importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_YES }
  internal val more = RosterControl(context).apply { testId = "bots-show-more" }
  private val moreText = rosterLabel(context)
  private val frames = HashMap<View, Rect>()

  /** Height this view last measured for its width, in dp; what it asks Yoga for. */
  var measuredHeightDp = 0.0
    private set
  private var lastRequest: Pair<Double, Int>? = null
  private var propsAppliedAt: Long? = null
  private var stamped = false
  private var framePending = false
  private val firstFrame = Choreographer.FrameCallback { stampFirstFrame() }
  /** A populated model arrived and its first frame is not stamped yet. */
  val awaitingFirstFrame get() = propsAppliedAt != null && !stamped

  init {
    clipChildren = false
    clipToPadding = false
    setWillNotDraw(false)
    more.onTap = { send("toggleMore", null) }
    more.pressedAlpha = 0.75f
    more.fill.setStroke(density.toInt().coerceAtLeast(1), 0)
  }

  // MARK: model

  fun setModelJson(json: String) {
    if (json == lastJson || failed) return
    lastJson = json
    val next = try {
      RosterModelDecoder.decode(json)
    } catch (error: RosterModelException) {
      fail(error.reason)
      return
    }
    model = next
    reconcile(next)
    if (!next.populated || next.rows.isEmpty()) {
      propsAppliedAt = null
      cancelFrame()
    } else if (!stamped && propsAppliedAt == null) {
      propsAppliedAt = SystemClock.uptimeMillis()
    }
    requestLayout()
    invalidate()
  }

  private fun fail(reason: String) {
    failed = true
    propsAppliedAt = null
    cancelFrame()
    Log.e(TAG, "unsupported model: $reason")
    emit("onUnsupported", mapOf("reason" to reason))
  }

  /** Events leave through here (tests read them without a JS runtime). */
  internal open fun emit(name: String, payload: Map<String, Any>) {
    when (name) {
      "onRosterAction" -> onRosterAction(payload)
      "onFirstPopulatedDisplay" -> onFirstPopulatedDisplay(payload)
      "onUnsupported" -> onUnsupported(payload)
    }
  }

  /** Asks Yoga for this height (dp). Tests read the requests. */
  internal open fun requestHeight(heightDp: Double) {
    shadowNodeProxy.setStyleSize(null, heightDp)
  }

  private fun send(kind: String, botId: String?) {
    val model = model ?: return
    val payload = HashMap<String, Any>()
    payload["kind"] = kind
    payload["epoch"] = model.epoch
    if (botId != null) payload["botId"] = botId
    emit("onRosterAction", payload)
  }

  /** Keeps one view per bot id, so a status, face or photo change updates a view in place. */
  private fun reconcile(model: RosterModelData) {
    val palette = model.palette
    val pinned = model.pinned
    val listed = model.listed
    tiles.keys.filter { id -> pinned.none { it.id == id } }.forEach { id ->
      tiles.remove(id)?.let { removeView(it.button); removeView(it.unpin) }
    }
    rows.keys.filter { id -> listed.none { it.id == id } }.forEach { id ->
      rows.remove(id)?.let { removeView(it.button); removeView(it.pin) }
    }
    for (row in pinned) {
      val tile = tiles.getOrPut(row.id) { makeTile(row.id) }
      tile.button.contentDescription = row.label
      tile.avatar.bind(row.avatar, row.needsYouDot, palette)
      tile.name.text = row.name
      tile.name.setTextColor(palette.foreground)
      tile.subtitle.text = row.subtitle
      tile.subtitle.setTextColor(palette.foregroundMuted)
      tile.subtitle.visibility = if (row.showSubtitle) View.VISIBLE else View.GONE
      tile.unpin.visibility = if (row.unpin == null) View.GONE else View.VISIBLE
      tile.unpin.contentDescription = row.unpin?.label
      tile.unpinText.text = row.unpin?.text
      tile.unpinText.setTextColor(palette.foregroundMuted)
      tile.unpin.restingFill = palette.groupedCard
      tile.unpin.fill.setStroke(dp(1.0), palette.border)
      tile.unpinIcon.paths = model.pinIcon
      tile.unpinIcon.color = palette.iconMuted
    }
    for (row in listed) {
      val view = rows.getOrPut(row.id) { makeRow(row.id) }
      view.button.contentDescription = row.label
      view.button.pressedFill = palette.rowHover
      view.avatar.bind(row.avatar, row.needsYouDot, palette)
      view.name.text = row.name
      view.name.setTextColor(palette.foreground)
      val chip = row.status != "plain"
      view.subtitle.visibility = if (chip) View.GONE else View.VISIBLE
      view.subtitle.text = row.subtitle
      view.subtitle.setTextColor(palette.foregroundMuted)
      view.chip.visibility = if (chip) View.VISIBLE else View.GONE
      view.chip.restingFill = palette.groupedCard
      view.chip.fill.setStroke(dp(1.0), palette.border)
      view.chip.testId = if (row.status == "needsYou") "bot-row-status-needs-you" else "bot-row-status-working"
      view.chipDot.restingFill = if (row.status == "needsYou") palette.attention else palette.statusOnline
      view.chipText.text = row.subtitle
      view.chipText.setTextColor(if (row.status == "needsYou") palette.foreground else palette.foregroundMuted)
      view.chevron.paths = CHEVRON
      view.chevron.color = palette.iconMuted
      view.pin.visibility = if (row.pin == null) View.GONE else View.VISIBLE
      view.pin.contentDescription = row.pin?.label
      view.pin.isEnabled = row.pin?.enabled ?: false
      view.pin.restingAlpha = if (row.pin?.enabled == false) 0.4f else 1f
      view.pinIcon.paths = model.pinIcon
      view.pinIcon.color = palette.iconMuted
    }
    header.text = model.listHeader
    header.contentDescription = model.listHeader
    header.setTextColor(palette.foregroundMuted)
    header.visibility = if (model.listHeader == null || listed.isEmpty()) View.GONE else View.VISIBLE
    if (header.parent == null) addView(header)
    more.visibility = if (model.more == null || listed.isEmpty()) View.GONE else View.VISIBLE
    more.contentDescription = model.more
    moreText.text = model.more
    moreText.setTextColor(palette.foreground)
    more.restingFill = palette.groupedCard
    more.fill.setStroke(dp(1.0), palette.border)
    if (more.parent == null) addView(more)
    order(pinned, listed)
  }

  /** Children in reading order (grid, header, rows, Show more), so TalkBack reads them as React Native did. */
  private fun order(pinned: List<RosterRowModel>, listed: List<RosterRowModel>) {
    val wanted = ArrayList<View>()
    for (row in pinned) tiles[row.id]?.let { wanted.add(it.button); wanted.add(it.unpin) }
    wanted.add(header)
    for (row in listed) rows[row.id]?.let { wanted.add(it.button); wanted.add(it.pin) }
    wanted.add(more)
    if ((0 until childCount).map { getChildAt(it) } == wanted) return
    detachAllViewsFromParent()
    wanted.forEachIndexed { index, view -> attachViewToParent(view, index, view.layoutParams ?: generateDefaultLayoutParams()) }
    requestLayout()
  }

  private fun makeTile(id: String): RosterTile {
    val tile = RosterTile(context, loader)
    tile.button.onTap = { send("open", id) }
    tile.button.pressedAlpha = 0.8f
    tile.button.testId = "bots-pinned-$id"
    tile.unpin.onTap = { send("unpin", id) }
    tile.unpin.pressedAlpha = 0.75f
    tile.unpin.testId = "bots-unpin-$id"
    tile.name.gravity = Gravity.CENTER
    tile.subtitle.gravity = Gravity.CENTER
    addView(tile.button)
    addView(tile.unpin)
    return tile
  }

  private fun makeRow(id: String): RosterRow {
    val row = RosterRow(context, loader)
    row.button.onTap = { send("open", id) }
    row.button.testId = "bots-row-$id"
    row.pin.onTap = { send("pin", id) }
    row.pin.pressedAlpha = 0.7f
    row.pin.testId = "bots-pin-$id"
    addView(row.button)
    addView(row.pin)
    return row
  }

  // MARK: layout

  private fun dp(value: Double) = Math.round(value * density).toInt()

  private fun style(label: TextView, size: Double, weight: Int, scale: Double, tabular: Boolean = false) {
    label.setTextSize(TypedValue.COMPLEX_UNIT_PX, (size * scale * density).toFloat())
    label.typeface = if (Build.VERSION.SDK_INT >= 28) {
      Typeface.create(Typeface.DEFAULT, weight, false)
    } else if (weight >= 500) {
      Typeface.create("sans-serif-medium", Typeface.NORMAL)
    } else {
      Typeface.DEFAULT
    }
    label.fontFeatureSettings = if (tabular) "tnum" else null
  }

  /** The label's natural line height in dp. */
  private fun lineDp(label: TextView): Double {
    val metrics = label.paint.fontMetrics
    return ceil((metrics.descent - metrics.ascent) / density).toDouble()
  }

  private fun textWidthDp(label: TextView, text: String?): Double =
    if (text.isNullOrEmpty()) 0.0 else ceil(label.paint.measureText(text) / density).toDouble()

  private fun put(view: View, x: Double, y: Double, w: Double, h: Double) {
    frames[view] = Rect(dp(x), dp(y), dp(x) + dp(w), dp(y) + dp(h))
  }

  private fun putControl(control: RosterControl, x: Double, y: Double, w: Double, h: Double) {
    val slop = control.hitSlop
    frames[control] = Rect(dp(x) - slop, dp(y) - slop, dp(x) + dp(w) + slop, dp(y) + dp(h) + slop)
  }

  /** Frames every child for this width (dp) and returns the content height in dp (the React Native classes). */
  internal fun layoutContent(width: Double): Double {
    val model = model ?: return 0.0
    val scale = if (model.fontScale > 0) model.fontScale else 1.0
    val pinned = model.pinned
    val listed = model.listed
    frames.clear()
    val content = max(0.0, width - 32)
    val only = pinned.size == 1 && pinned[0].showSubtitle
    val widths = pinned.map { row ->
      val tile = tiles.getValue(row.id)
      style(tile.name, 14.0, 500, scale)
      style(tile.subtitle, 13.0, 400, scale, tabular = true)
      if (only) {
        min(280.0, min(content, max(66.0, max(textWidthDp(tile.name, row.name), textWidthDp(tile.subtitle, row.subtitle))) + 16))
      } else {
        min(112.0, max(96.0, content * 0.31))
      }
    }
    val lines = ArrayList<List<Int>>()
    var line = ArrayList<Int>()
    var used = 0.0
    widths.forEachIndexed { index, w ->
      if (line.isNotEmpty() && used + w > content + 0.01) {
        lines.add(line)
        line = ArrayList()
        used = 0.0
      }
      line.add(index)
      used += w
    }
    if (line.isNotEmpty()) lines.add(line)
    var gridY = 12.0
    lines.forEachIndexed { lineIndex, members ->
      if (lineIndex > 0) gridY += 16
      val total = members.sumOf { widths[it] }
      val around = max(0.0, content - total) / members.size
      var x = 16 + around / 2
      var lineHeight = 0.0
      for (index in members) {
        val row = pinned[index]
        val tile = tiles.getValue(row.id)
        val tileWidth = widths[index]
        val inner = if (only) tileWidth - 16 else tileWidth
        val innerX = x + if (only) 8.0 else 0.0
        val nameHeight = lineDp(tile.name)
        tile.button.place(tile.avatar, dp((inner - 66) / 2), 0, dp(66.0), dp(66.0))
        tile.button.place(tile.name, 0, dp(76.0), dp(inner), dp(nameHeight))
        var buttonHeight = 76 + nameHeight
        if (row.showSubtitle) {
          val subtitleHeight = lineDp(tile.subtitle)
          tile.button.place(tile.subtitle, 0, dp(buttonHeight + 2), dp(inner), dp(subtitleHeight))
          buttonHeight += 2 + subtitleHeight
        } else {
          tile.button.place(tile.subtitle, 0, 0, 0, 0)
        }
        putControl(tile.button, innerX, gridY, inner, buttonHeight)
        var tileHeight = buttonHeight
        if (row.unpin != null) {
          style(tile.unpinText, 13.0, 400, scale)
          tile.unpin.hitSlop = dp(6.0)
          val textHeight = ceil(17 * scale)
          val pillWidth = min(tileWidth, 2 + 10 + 14 + 4 + textWidthDp(tile.unpinText, row.unpin.text) + 10)
          val pillHeight = max(36.0, textHeight + 8 + 2)
          tile.unpin.fill.cornerRadius = (dp(pillHeight) / 2f)
          tile.unpin.place(tile.unpinIcon, dp(11.0), dp((pillHeight - 14) / 2), dp(14.0), dp(14.0))
          tile.unpin.place(tile.unpinText, dp(29.0), dp((pillHeight - textHeight) / 2), dp(max(0.0, pillWidth - 40)), dp(textHeight))
          putControl(tile.unpin, x + (tileWidth - pillWidth) / 2, gridY + buttonHeight + 4, pillWidth, pillHeight)
          tileHeight += 4 + pillHeight
        }
        lineHeight = max(lineHeight, tileHeight)
        x += tileWidth + around
      }
      gridY += lineHeight
    }
    var y = gridY + 20

    if (listed.isNotEmpty()) {
      if (header.visibility == View.VISIBLE) {
        style(header, 13.0, 500, scale)
        val headerHeight = lineDp(header)
        put(header, 20.0, y, max(0.0, width - 40), headerHeight)
        y += headerHeight + 4
      }
      for (row in listed) {
        val view = rows.getValue(row.id)
        style(view.name, 16.0, 600, scale)
        style(view.subtitle, 13.0, 400, scale, tabular = true)
        val pinWidth = if (row.pin == null) 0.0 else 44.0
        val buttonWidth = max(0.0, width - 12 - pinWidth)
        val textX = 20.0 + 34 + 14
        val textWidth = max(0.0, buttonWidth - 8 - 12 - 14 - textX)
        val nameHeight = lineDp(view.name)
        val subtitleHeight: Double
        var chipWidth = 0.0
        if (row.status == "plain") {
          subtitleHeight = lineDp(view.subtitle)
        } else {
          style(view.chipText, 13.0, if (row.status == "needsYou") 500 else 400, scale)
          val lineHeight = ceil(17 * scale)
          subtitleHeight = lineHeight + 4 + 2
          chipWidth = min(textWidth, 1 + 10 + 8 + 6 + textWidthDp(view.chipText, row.subtitle) + 10 + 1)
          view.chip.fill.cornerRadius = dp(subtitleHeight) / 2f
          view.chipDot.fill.cornerRadius = dp(4.0).toFloat()
          view.chip.place(view.chipDot, dp(11.0), dp((subtitleHeight - 8) / 2), dp(8.0), dp(8.0))
          view.chip.place(view.chipText, dp(25.0), dp(3.0), dp(max(0.0, chipWidth - 36)), dp(lineHeight))
        }
        val rowHeight = max(64.0, 12 + nameHeight + 4 + subtitleHeight + 12)
        val textTop = (rowHeight - (nameHeight + 4 + subtitleHeight)) / 2
        val subtitleY = textTop + nameHeight + 4
        view.button.place(view.avatar, dp(20.0), dp((rowHeight - 34) / 2), dp(34.0), dp(34.0))
        view.button.place(view.name, dp(textX), dp(textTop), dp(textWidth), dp(nameHeight))
        view.button.place(view.subtitle, dp(textX), dp(subtitleY), dp(textWidth), dp(subtitleHeight))
        view.button.place(view.chip, dp(textX), dp(subtitleY), dp(chipWidth), dp(subtitleHeight))
        view.button.place(view.chevron, dp(buttonWidth - 8 - 12), dp((rowHeight - 12) / 2), dp(12.0), dp(12.0))
        putControl(view.button, 0.0, y, buttonWidth, rowHeight)
        view.pin.hitSlop = dp(2.0)
        view.pin.place(view.pinIcon, dp(14.5), dp(14.5), dp(15.0), dp(15.0))
        view.pin.fill.cornerRadius = dp(22.0).toFloat()
        putControl(view.pin, width - 12 - 44, y + (rowHeight - 44) / 2, 44.0, 44.0)
        y += rowHeight
      }
      if (more.visibility == View.VISIBLE) {
        style(moreText, 14.0, 500, scale)
        val lineHeight = ceil(19 * scale)
        val moreHeight = max(44.0, lineHeight + 16 + 2)
        val moreWidth = min(max(0.0, width - 40), 2 + 14 + textWidthDp(moreText, model.more) + 14)
        y += 8
        more.fill.cornerRadius = dp(moreHeight) / 2f
        more.place(moreText, dp(15.0), dp((moreHeight - lineHeight) / 2), dp(max(0.0, moreWidth - 30)), dp(lineHeight))
        putControl(more, 20.0, y, moreWidth, moreHeight)
        y += moreHeight
      }
      y += 16
    }
    return ceil(y)
  }

  override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
    val widthPx = MeasureSpec.getSize(widthMeasureSpec)
    measuredHeightDp = if (widthPx > 0) layoutContent(widthPx / density.toDouble()) else 0.0
    for ((child, frame) in frames) {
      child.measure(
        MeasureSpec.makeMeasureSpec(frame.width(), MeasureSpec.EXACTLY),
        MeasureSpec.makeMeasureSpec(frame.height(), MeasureSpec.EXACTLY),
      )
    }
    // Yoga owns this view's frame; the measured height goes to Yoga through requestHeight.
    val heightPx = if (MeasureSpec.getMode(heightMeasureSpec) == MeasureSpec.UNSPECIFIED) {
      dp(measuredHeightDp)
    } else {
      MeasureSpec.getSize(heightMeasureSpec)
    }
    setMeasuredDimension(widthPx, heightPx)
  }

  override fun onLayout(changed: Boolean, left: Int, top: Int, right: Int, bottom: Int) {
    for (index in 0 until childCount) {
      val child = getChildAt(index)
      val frame = frames[child]
      if (frame == null || child.visibility == View.GONE) child.layout(0, 0, 0, 0)
      else child.layout(frame.left, frame.top, frame.right, frame.bottom)
    }
    // Yoga has not applied the measured height (a new model, or a request dropped before Fabric's state
    // existed): ask once per height and frame. Android's state update has no dedup of its own; a new frame
    // or a new attach asks again, and matching heights ask nothing.
    val currentDp = (bottom - top) / density.toDouble()
    if (model != null && right > left && abs(measuredHeightDp - currentDp) > 0.5) {
      val key = measuredHeightDp to (bottom - top)
      if (lastRequest != key) {
        lastRequest = key
        requestHeight(measuredHeightDp)
      }
    }
  }

  override fun onAttachedToWindow() {
    super.onAttachedToWindow()
    lastRequest = null
    requestLayout()
  }

  private fun cancelFrame() {
    if (framePending) Choreographer.getInstance().removeFrameCallback(firstFrame)
    framePending = false
  }

  override fun onDetachedFromWindow() {
    cancelFrame()
    super.onDetachedFromWindow()
  }

  // MARK: first populated frame

  override fun dispatchDraw(canvas: Canvas) {
    super.dispatchDraw(canvas)
    if (awaitingFirstFrame && !framePending && width > 0 && model?.rows?.isNotEmpty() == true) {
      framePending = true
      Choreographer.getInstance().postFrameCallback(firstFrame)
    }
  }

  private fun stampFirstFrame() {
    framePending = false
    val appliedAt = propsAppliedAt ?: return
    val model = model ?: return
    if (stamped || !model.populated || model.rows.isEmpty()) return
    stamped = true
    val now = SystemClock.uptimeMillis()
    val propsToFrameMs = (now - appliedAt).toDouble()
    val sinceStartMs = (now - Process.getStartUptimeMillis()).toDouble()
    Log.i(
      TAG,
      "first populated rows=${model.rows.size} source=${model.source} propsToFrameMs=$propsToFrameMs sinceProcessStartMs=$sinceStartMs",
    )
    emit(
      "onFirstPopulatedDisplay",
      mapOf(
        "rows" to model.rows.size,
        "source" to model.source,
        "propsToFrameMs" to propsToFrameMs,
        "sinceProcessStartMs" to sinceStartMs,
      ),
    )
  }
}
