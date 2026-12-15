package expo.modules.goatthreadfeed

import android.content.Context
import android.graphics.Paint
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.text.SpannableStringBuilder
import android.text.Spanned
import android.text.SpannedString
import android.text.TextPaint
import android.text.TextUtils
import android.text.style.BackgroundColorSpan
import android.text.style.ClickableSpan
import android.text.style.ForegroundColorSpan
import android.text.style.MetricAffectingSpan
import android.text.style.StrikethroughSpan
import android.text.style.StyleSpan
import android.util.TypedValue
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.widget.FrameLayout
import android.widget.HorizontalScrollView
import android.widget.LinearLayout
import android.widget.TextView
import androidx.recyclerview.widget.RecyclerView

/** What a holder can ask of the feed view (events, toggles, markdown caches, the WebView pool). */
interface FeedHolderHost {
  val theme: FeedTheme
  val webViews: FeedWebViewPool
  fun emit(event: String, payload: Map<String, Any?>)
  fun isCollapsed(row: FeedRow): Boolean
  fun toggle(row: FeedRow, collapsed: Boolean)
  /** Parsed blocks for the row's text plus how many leading blocks are unchanged since the last call. */
  fun markdown(rowId: String, text: String): Pair<List<MarkdownBlock>, Int>
  /** Optional view-scoped immutable styled text cache for settled markdown blocks. */
  fun cachedBlockText(key: Any): CharSequence? = null
  fun putCachedBlockText(key: Any, value: CharSequence) = Unit
  /** Optional view-scoped pool of detached markdown block views to avoid recreating selectable TextViews on scroll. */
  fun blockViewPool(): MarkdownBlockViewPool? = null
}

/** Bounded per-feed pool for detached markdown child views (main thread only). */
class MarkdownBlockViewPool(private val touchSlop: Int) {
  private val textViews = ArrayList<FeedLinkTextView>(16)
  private val codeViews = ArrayList<HorizontalScrollView>(4)
  private val formulas = ArrayList<FeedFormulaView>()
  private val ruleViews = ArrayList<View>(4)

  internal fun acquireText(context: Context): FeedLinkTextView =
    if (textViews.isNotEmpty()) textViews.removeAt(textViews.lastIndex)
    else FeedLinkTextView(context, touchSlop).apply { tag = TextBlockState() }

  internal fun acquireFormula(context: Context) = formulas.removeLastOrNull() ?: FeedFormulaView(context)

  internal fun acquireCode(): HorizontalScrollView? =
    if (codeViews.isNotEmpty()) codeViews.removeAt(codeViews.lastIndex) else null

  internal fun acquireRule(context: Context): View =
    if (ruleViews.isNotEmpty()) ruleViews.removeAt(ruleViews.lastIndex)
    else View(context).apply { tag = RuleBlockState() }

  internal fun recycle(view: View) {
    when {
      view is FeedFormulaView -> if (formulas.size < 4) formulas.add(view)
      view is FeedLinkTextView -> {
        if (textViews.size >= 24) return
        view.resetForPool()
        val state = view.tag as? TextBlockState
        if (state != null && state.isQuote) {
          view.background = null
          view.setPadding(0, 0, 0, 0)
          state.isQuote = false
        }
        textViews.add(view)
      }
      view is HorizontalScrollView && view.tag is CodeBlockState -> {
        if (codeViews.size >= 6) return
        val state = view.tag as CodeBlockState
        state.code = null
        (view.getChildAt(0) as? TextView)?.text = ""
        view.scrollTo(0, 0)
        view.setOnLongClickListener(null)
        codeViews.add(view)
      }
      view.tag is RuleBlockState -> {
        if (ruleViews.size >= 6) return
        ruleViews.add(view)
      }
    }
  }

  fun clear() {
    formulas.clear()
    textViews.clear()
    codeViews.clear()
    ruleViews.clear()
  }
}

internal fun Context.dp(value: Float): Int =
  (value * resources.displayMetrics.density).toInt()

internal fun rounded(color: Int, radius: Float, stroke: Int? = null, strokeWidth: Int = 1): GradientDrawable =
  GradientDrawable().apply {
    setColor(color)
    cornerRadius = radius
    if (stroke != null) setStroke(strokeWidth, stroke)
  }

/** Sets a typeface on any API level (weights stop at semibold, DESIGN.md). */
private class FontSpan(private val typeface: Typeface) : MetricAffectingSpan() {
  override fun updateDrawState(paint: TextPaint) { paint.typeface = typeface }
  override fun updateMeasureState(paint: TextPaint) { paint.typeface = typeface }
}

/** Stateless link span so immutable SpannedString instances can be cached safely across holders. */
private class FeedLinkSpan(
  private val color: Int,
  private val url: String,
  private val image: Boolean,
) : ClickableSpan() {
  override fun onClick(widget: View) {
    (widget.parent as? FeedMarkdownBlocks)?.onLink?.invoke(url, image)
  }

  override fun updateDrawState(paint: TextPaint) {
    paint.color = color
    paint.isUnderlineText = false
  }
}

internal val SEMIBOLD: Typeface = Typeface.create("sans-serif-medium", Typeface.NORMAL)

private val FONT_METRICS_SCRATCH = ThreadLocal.withInitial { Paint.FontMetricsInt() }

internal fun TextView.applyText(theme: FeedTheme, size: Float, line: Float, color: Int) {
  val dm = resources.displayMetrics
  val wantedSizePx = TypedValue.applyDimension(TypedValue.COMPLEX_UNIT_SP, size, dm)
  if (textSize != wantedSizePx) {
    setTextSize(TypedValue.COMPLEX_UNIT_PX, wantedSizePx)
  }
  val colors = textColors
  if (colors == null || colors.isStateful || currentTextColor != color) {
    setTextColor(color)
  }
  val fm = FONT_METRICS_SCRATCH.get()!!
  paint.getFontMetricsInt(fm)
  val natural = fm.descent - fm.ascent
  val wantedLinePx = TypedValue.applyDimension(TypedValue.COMPLEX_UNIT_SP, line, dm)
  val extra = maxOf(0f, wantedLinePx - natural)
  if (lineSpacingExtra != extra || lineSpacingMultiplier != 1f) {
    setLineSpacing(extra, 1f)
  }
}

private data class BlockRenderKey(val block: MarkdownBlock, val palette: MarkdownPalette)

private class CodeBlockState(
  var bg: GradientDrawable? = null,
  var bgColor: Int = 0,
  var borderColor: Int = 0,
  var theme: FeedTheme? = null,
  var palette: MarkdownPalette? = null,
  var code: String? = null,
)

private class TextBlockState(
  var isQuote: Boolean = false,
  var bg: GradientDrawable? = null,
  var quoteBg: Int = 0,
  var quoteBorder: Int = 0,
)

private class RuleBlockState(var color: Int = 0, var initialized: Boolean = false)

/** Renders markdown blocks; a streaming append restyles only the blocks that changed. */
class FeedMarkdownBlocks(context: Context) : LinearLayout(context) {
  internal var boundRow: String? = null
  private var mathEnabled = true
  private var hasFormula = false
  private var rendered: List<MarkdownBlock> = emptyList()
  private val dp8 = context.dp(8f)
  private val dp10 = context.dp(10f)
  private val dp12 = context.dp(12f)
  var onLink: ((String, Boolean) -> Unit)? = null
  var onCopyCode: ((String) -> Unit)? = null
  /** Block views restyled by the last render (parity with iOS FeedMarkdownView.lastTouched). */
  var lastTouched: Int = 0
    private set

  init { orientation = VERTICAL }

  fun render(blocks: List<MarkdownBlock>, theme: FeedTheme, palette: MarkdownPalette, unchangedPrefix: Int, force: Boolean) {
    render(blocks, theme, palette, unchangedPrefix, force, host = null, cacheTail = true)
  }

  internal fun render(
    blocks: List<MarkdownBlock>,
    theme: FeedTheme,
    palette: MarkdownPalette,
    unchangedPrefix: Int,
    force: Boolean,
    host: FeedHolderHost?,
    cacheTail: Boolean,
  ) {
    lastTouched = 0
    mathEnabled = theme.mathRenderingEnabled
    val pool = host?.blockViewPool()
    val skip = if (force) 0 else minOf(unchangedPrefix, rendered.size, childCount, blocks.size)
    val lastIdx = blocks.size - 1
    for (index in skip until blocks.size) {
      val block = blocks[index]
      if (!force && index < rendered.size && index < childCount && rendered[index] == block) continue
      lastTouched++
      val allowCache = host != null && (cacheTail || index < lastIdx)
      style(viewFor(index, block, pool), block, theme, palette, if (allowCache) host else null)
    }
    while (childCount > blocks.size) {
      val removed = getChildAt(childCount - 1)
      removeViewAt(childCount - 1)
      pool?.recycle(removed)
    }
    rendered = blocks
  }

  private fun viewFor(index: Int, block: MarkdownBlock, pool: MarkdownBlockViewPool?): View {
    val formula = if (mathEnabled && block is MarkdownBlock.Paragraph) block.runs.singleOrNull() else null
    val standalone = formula?.kind == MarkdownRun.Kind.MATH && formula.text.isDisplayMath()
    val wantsCode = block is MarkdownBlock.Code
    val wantsRule = block === MarkdownBlock.Rule
    if (index < childCount) {
      val existing = getChildAt(index)
      val fits = when {
        standalone -> existing is FeedFormulaView
        wantsCode -> existing is HorizontalScrollView && existing !is FeedFormulaView
        wantsRule -> existing.tag is RuleBlockState
        else -> existing is TextView
      }
      if (fits) return existing
      removeViewAt(index)
      pool?.recycle(existing)
    }
    val view: View = when {
      standalone -> pool?.acquireFormula(context) ?: FeedFormulaView(context)
      wantsCode -> {
        val reused = pool?.acquireCode()
        if (reused != null) {
          val state = reused.tag as CodeBlockState
          reused.setOnLongClickListener {
            onCopyCode?.invoke(state.code ?: "")
            true
          }
          reused
        } else {
          val state = CodeBlockState()
          HorizontalScrollView(context).apply {
            isHorizontalScrollBarEnabled = false
            tag = state
            setPadding(dp12, dp10, dp12, dp10)
            setOnLongClickListener {
              onCopyCode?.invoke(state.code ?: "")
              true
            }
            addView(TextView(context).apply { typeface = Typeface.MONOSPACE; setTextIsSelectable(true) })
          }
        }
      }
      wantsRule -> pool?.acquireRule(context) ?: View(context).apply { tag = RuleBlockState() }
      else -> pool?.acquireText(context) ?: FeedLinkTextView(context).apply { tag = TextBlockState() }
    }
    val params = LayoutParams(LayoutParams.MATCH_PARENT, if (wantsRule) 1 else LayoutParams.WRAP_CONTENT)
    params.topMargin = if (index == 0) 0 else dp8
    addView(view, minOf(index, childCount), params)
    return view
  }

  private fun runs(owner: TextView, runs: List<MarkdownRun>, palette: MarkdownPalette, out: SpannableStringBuilder, heading: Boolean = false) {
    for (run in runs) {
      val start = out.length
      val codeLabel = run.kind == MarkdownRun.Kind.LINK && run.text.length > 2 && run.text.startsWith("\u0060") && run.text.endsWith("\u0060")
      val text = when {
        run.kind == MarkdownRun.Kind.IMAGE -> "▧ " + run.text.ifEmpty { run.url ?: "" }
        codeLabel -> run.text.substring(1, run.text.length - 1)
        else -> run.text
      }
      out.append(text)
      val end = out.length
      val flags = Spanned.SPAN_EXCLUSIVE_EXCLUSIVE
      val mono = run.kind == MarkdownRun.Kind.CODE || codeLabel
      if (mono) out.setSpan(FontSpan(Typeface.MONOSPACE), start, end, flags)
      if (run.bold || heading) {
        if (mono) out.setSpan(StyleSpan(Typeface.BOLD), start, end, flags)
        else out.setSpan(FontSpan(SEMIBOLD), start, end, flags)
      }
      if (run.italic) out.setSpan(StyleSpan(Typeface.ITALIC), start, end, flags)
      if (run.strike) out.setSpan(StrikethroughSpan(), start, end, flags)
      when (run.kind) {
        MarkdownRun.Kind.MATH -> if (mathEnabled) {
          hasFormula = true
          out.setSpan(FeedMathSpan(run.text, owner, this, false), start, end, flags)
        }
        MarkdownRun.Kind.TEXT -> if (run.bold) out.setSpan(ForegroundColorSpan(palette.strong), start, end, flags)
        MarkdownRun.Kind.CODE -> {
          out.setSpan(ForegroundColorSpan(palette.codeText), start, end, flags)
          out.setSpan(BackgroundColorSpan(palette.codeBackground), start, end, flags)
        }
        MarkdownRun.Kind.LINK, MarkdownRun.Kind.IMAGE -> {
          val url = run.url ?: ""
          val image = run.kind == MarkdownRun.Kind.IMAGE
          out.setSpan(FeedLinkSpan(palette.link, url, image), start, end, flags)
        }
      }
    }
  }

  private fun buildBlockCharSequence(owner: TextView, block: MarkdownBlock, palette: MarkdownPalette, freeze: Boolean): CharSequence {
    // Plain unstyled 1-run fast path: skip SpannableStringBuilder and span allocations entirely.
    when (block) {
      is MarkdownBlock.Paragraph -> {
        val r = block.runs
        if (r.isEmpty()) return ""
        if (r.size == 1) {
          val only = r[0]
          if (only.kind == MarkdownRun.Kind.TEXT && !only.bold && !only.italic && !only.strike) return only.text
        }
      }
      is MarkdownBlock.Quote -> {
        val r = block.runs
        if (r.isEmpty()) return ""
        if (r.size == 1) {
          val only = r[0]
          if (only.kind == MarkdownRun.Kind.TEXT && !only.bold && !only.italic && !only.strike) return only.text
        }
      }
      else -> Unit
    }

    val out = SpannableStringBuilder()
    when (block) {
      is MarkdownBlock.Paragraph -> runs(owner, block.runs, palette, out)
      is MarkdownBlock.Heading -> runs(owner, block.runs, palette, out, heading = true)
      is MarkdownBlock.Quote -> runs(owner, block.runs, palette, out)
      is MarkdownBlock.ListBlock -> {
        val items = block.items
        for (index in items.indices) {
          out.append(if (block.ordered) (block.start + index).toString() + ".  " else "•  ")
          runs(owner, items[index], palette, out)
          if (index < items.size - 1) out.append("\n")
        }
      }
      else -> Unit
    }
    if (!freeze) return out
    return if (out.getSpans(0, out.length, Any::class.java).isEmpty()) out.toString() else SpannedString(out)
  }

  private fun style(view: View, block: MarkdownBlock, theme: FeedTheme, palette: MarkdownPalette, cacheHost: FeedHolderHost?) {
    if (view is FeedFormulaView && block is MarkdownBlock.Paragraph) {
      view.bind(block.runs.single().text, theme, palette, this)
      return
    }
    if (block is MarkdownBlock.Code && view is HorizontalScrollView) {
      val code = view.getChildAt(0) as TextView
      val state = (view.tag as? CodeBlockState) ?: CodeBlockState().also { view.tag = it }
      val border = theme.borderSubtleColor
      if (state.bg == null || state.bgColor != palette.codeBackground || state.borderColor != border) {
        val drawable = state.bg ?: rounded(palette.codeBackground, dp10.toFloat(), border).also {
          state.bg = it
          view.background = it
        }
        drawable.setColor(palette.codeBackground)
        drawable.setStroke(1, border)
        state.bgColor = palette.codeBackground
        state.borderColor = border
      }
      if (state.theme !== theme || state.palette != palette) {
        code.applyText(theme, theme.code.first, theme.code.second, palette.codeText)
        state.theme = theme
        state.palette = palette
      }
      if (state.code != block.code) {
        state.code = block.code
        code.text = block.code.ifEmpty { " " }
      }
      return
    }
    if (block === MarkdownBlock.Rule) {
      val state = (view.tag as? RuleBlockState) ?: RuleBlockState().also { view.tag = it }
      if (!state.initialized || state.color != palette.rule) {
        view.setBackgroundColor(palette.rule)
        state.color = palette.rule
        state.initialized = true
      }
      return
    }
    val text = view as? TextView ?: return
    val state = (text.tag as? TextBlockState) ?: TextBlockState().also { text.tag = it }
    var size = theme.body.first
    var line = theme.body.second
    if (block is MarkdownBlock.Quote) {
      if (!state.isQuote || state.quoteBg != palette.quoteBackground || state.quoteBorder != palette.quoteBorder) {
        val drawable = state.bg ?: rounded(palette.quoteBackground, dp8.toFloat(), palette.quoteBorder).also { state.bg = it }
        drawable.setColor(palette.quoteBackground)
        drawable.setStroke(1, palette.quoteBorder)
        if (text.background !== drawable) text.background = drawable
        if (!state.isQuote) text.setPadding(dp10, dp8, dp10, dp8)
        state.isQuote = true
        state.quoteBg = palette.quoteBackground
        state.quoteBorder = palette.quoteBorder
      }
    } else {
      if (state.isQuote) {
        text.background = null
        text.setPadding(0, 0, 0, 0)
        state.isQuote = false
      }
      if (block is MarkdownBlock.Heading) {
        size = theme.headings[(block.level - 1).coerceIn(0, 5)]
        line = Math.ceil(size * 1.3).toFloat()
      }
    }

    text.applyText(theme, size, line, palette.body)
    hasFormula = false
    val content: CharSequence = if (cacheHost != null) {
      val key = BlockRenderKey(block, palette)
      cacheHost.cachedBlockText(key) ?: buildBlockCharSequence(text, block, palette, freeze = true).also {
        // View-bound spans cannot enter the styled text cache. Pixels are shared independently.
        if (!hasFormula) cacheHost.putCachedBlockText(key, it)
      }
    } else {
      buildBlockCharSequence(text, block, palette, freeze = false)
    }

    text.text = content
  }
}

/** Base holder: subclasses build their views once and bind rows; `updateText` handles streaming. */
abstract class FeedHolder(val root: ViewGroup, protected val host: FeedHolderHost) : RecyclerView.ViewHolder(root) {
  var row: FeedRow? = null
    private set
  protected val context: Context = root.context
  protected val theme: FeedTheme get() = host.theme

  fun bind(next: FeedRow) {
    row = next
    root.tag = "thread-feed-row-" + next.id
    render(next, full = true)
  }

  /** Streaming text changed: same holder, no rebind of the other views. */
  open fun updateText(next: FeedRow, lane: FeedLane) {
    row = next
    render(next, full = false)
  }

  protected abstract fun render(row: FeedRow, full: Boolean)

  protected fun emit(event: String, payload: Map<String, Any?> = emptyMap()) {
    val current = row ?: return
    host.emit(event, payload + ("rowId" to current.id))
  }

  protected fun linkHandler(): (String, Boolean) -> Unit = { url, image ->
    val target = FeedLinkTarget.classify(url, image)
    when (target.kind) {
      "web", "media", "goat" -> emit("onOpenLink", mapOf("url" to target.value))
      "file" -> emit("onOpenFileLink", mapOf("path" to target.value))
      "thread" -> emit("onOpenThread", mapOf("threadId" to target.value))
    }
  }

  protected fun label(size: Float, color: Int, semibold: Boolean = false): TextView = TextView(context).apply {
    applyText(theme, size, size + 5, color)
    if (semibold) typeface = SEMIBOLD
  }

  protected fun dot(color: Int): View = View(context).apply {
    background = GradientDrawable().apply { shape = GradientDrawable.OVAL; setColor(color) }
    layoutParams = LinearLayout.LayoutParams(context.dp(7f), context.dp(7f)).apply { marginEnd = context.dp(8f); gravity = Gravity.CENTER_VERTICAL }
  }

  protected fun button(title: String, primary: Boolean, action: () -> Unit): TextView = TextView(context).apply {
    text = title
    gravity = Gravity.CENTER
    typeface = SEMIBOLD
    applyText(theme, theme.small.first, theme.small.second, if (primary) theme.canvasColor else theme.foregroundColor)
    background = rounded(if (primary) theme.foregroundColor else theme.cardColor, context.dp(18f).toFloat(),
      if (primary) null else theme.borderColor)
    setPadding(context.dp(14f), context.dp(8f), context.dp(14f), context.dp(8f))
    minHeight = context.dp(40f)
    setOnClickListener { action() }
  }

  protected fun row(vararg views: View): LinearLayout = LinearLayout(context).apply {
    orientation = LinearLayout.HORIZONTAL
    gravity = Gravity.CENTER_VERTICAL
    views.forEach { addView(it) }
  }

  companion object {
    fun container(context: Context): LinearLayout = object : LinearLayout(context) {
      override fun onInitializeAccessibilityNodeInfo(info: android.view.accessibility.AccessibilityNodeInfo) {
        super.onInitializeAccessibilityNodeInfo(info)
        info.viewIdResourceName = tag as? String
      }
    }.apply {
      importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_YES
      orientation = LinearLayout.VERTICAL
      layoutParams = RecyclerView.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT)
      setPadding(context.dp(16f), context.dp(6f), context.dp(16f), context.dp(6f))
    }
  }
}

class MarkdownHolder(host: FeedHolderHost, private val kind: FeedKind) : FeedHolder(container(hostContext(host)), host) {
  private val header = TextView(context)
  private val bubble = FeedBubble(context)
  val body = FeedMarkdownBlocks(context)
  private var renderedRowId: String? = null
  private var bubbleBg: GradientDrawable? = null
  private var bubbleTheme: FeedTheme? = null
  private var headerTheme: FeedTheme? = null
  private var footerTheme: FeedTheme? = null
  private val dp4 = context.dp(4f)
  private val dp6 = context.dp(6f)
  private val dp18 = context.dp(18f).toFloat()

  /** Meta text and action buttons under user and assistant messages. */
  private val footer = LinearLayout(context).apply {
    orientation = LinearLayout.HORIZONTAL
    gravity = Gravity.CENTER_VERTICAL
  }
  private val actionViews = ArrayList<TextView>()
  private val actionClickListener = View.OnClickListener { v ->
    val id = v.tag as? String ?: return@OnClickListener
    emit("onRowAction", mapOf("actionId" to id))
  }
  private val metaView = TextView(context).apply {
    setPadding(dp4, dp6, dp4, dp6)
    isClickable = false
    visibility = View.GONE
  }

  init {
    val shell = root as LinearLayout
    body.onLink = linkHandler()
    body.onCopyCode = { code -> emit("onCopyCode", mapOf("code" to code)) }
    if (kind == FeedKind.REASONING) {
      shell.addView(header)
      header.setOnClickListener { row?.let { host.toggle(it, !host.isCollapsed(it)) } }
    }
    if (kind == FeedKind.USER) {
      shell.gravity = Gravity.END
      bubble.setPadding(context.dp(14f), context.dp(10f), context.dp(14f), context.dp(10f))
      bubble.addView(body)
      shell.addView(bubble, LinearLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT))
    } else {
      shell.addView(body)
    }
    if (kind == FeedKind.USER || kind == FeedKind.ASSISTANT) {
      footer.addView(metaView)
      shell.addView(footer, LinearLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT))
    }
  }

  override fun render(row: FeedRow, full: Boolean) {
    val currentTheme = theme
    val collapsed = kind == FeedKind.REASONING && host.isCollapsed(row)
    if (kind == FeedKind.REASONING) {
      header.text = (if (collapsed) "›  " else "⌄  ") + (row.string("label") ?: "")
      if (headerTheme !== currentTheme) {
        header.applyText(currentTheme, currentTheme.small.first, currentTheme.small.second, currentTheme.foregroundMutedColor)
        headerTheme = currentTheme
      }
      val nextVis = if (collapsed) View.GONE else View.VISIBLE
      if (body.visibility != nextVis) body.visibility = nextVis
      if (collapsed) return
    }
    if (kind == FeedKind.USER) {
      if (bubbleTheme !== currentTheme) {
        val drawable = bubbleBg ?: rounded(currentTheme.userBubbleColor, dp18).also {
          bubbleBg = it
          bubble.background = it
        }
        drawable.setColor(currentTheme.userBubbleColor)
        bubbleTheme = currentTheme
      }
      val nextAlpha = if (row.bool("pending") == true) 0.6f else 1f
      if (bubble.alpha != nextAlpha) bubble.alpha = nextAlpha
    }
    val palette = when (kind) {
      FeedKind.USER -> currentTheme.userPalette
      FeedKind.REASONING -> currentTheme.mutedPalette
      else -> currentTheme.assistantPalette
    }
    val (blocks, prefix) = host.markdown(row.id, row.text?.value ?: "")
    val same = !full && renderedRowId == row.id
    body.boundRow = row.id
    body.render(blocks, currentTheme, palette, if (same) prefix else 0, force = !same, host = host, cacheTail = !same)
    renderedRowId = row.id
    if (kind == FeedKind.USER || kind == FeedKind.ASSISTANT) renderFooter(row, same, currentTheme)
  }

  private fun renderFooter(row: FeedRow, same: Boolean, currentTheme: FeedTheme) {
    // Streamed tokens only mutate text lanes (never fields), so skip footer work on same-row streaming updates.
    if (same && footerTheme === currentTheme) return
    val themeChanged = footerTheme !== currentTheme
    if (themeChanged) {
      metaView.applyText(currentTheme, currentTheme.small.first - 2f, currentTheme.small.second, currentTheme.foregroundSecondaryColor)
      for (i in actionViews.indices) {
        actionViews[i].applyText(currentTheme, currentTheme.small.first - 2f, currentTheme.small.second, currentTheme.iconSubtleColor)
      }
    }
    val actions = row.fields["actions"]?.array ?: emptyList()
    val meta = row.string("meta")
    var visibleActions = 0
    for (action in actions) {
      val id = action["id"]?.string ?: continue
      val label = action["label"]?.string ?: continue
      val view = if (visibleActions < actionViews.size) {
        actionViews[visibleActions]
      } else {
        TextView(context).apply {
          setPadding(dp6, dp6, dp6, dp6)
          isClickable = true
          setOnClickListener(actionClickListener)
        }.also {
          actionViews.add(it)
          // Keep metaView as the final child of footer.
          footer.addView(it, footer.childCount - 1)
          it.applyText(currentTheme, currentTheme.small.first - 2f, currentTheme.small.second, currentTheme.iconSubtleColor)
        }
      }
      view.tag = id
      view.text = label
      view.contentDescription = label
      if (view.visibility != View.VISIBLE) view.visibility = View.VISIBLE
      visibleActions++
    }
    for (i in visibleActions until actionViews.size) {
      val extra = actionViews[i]
      if (extra.visibility != View.GONE) extra.visibility = View.GONE
    }
    if (!meta.isNullOrEmpty()) {
      metaView.text = meta
      if (metaView.visibility != View.VISIBLE) metaView.visibility = View.VISIBLE
    } else if (metaView.visibility != View.GONE) {
      metaView.visibility = View.GONE
    }
    val nextFooterVis = if (visibleActions == 0 && meta.isNullOrEmpty()) View.GONE else View.VISIBLE
    if (footer.visibility != nextFooterVis) footer.visibility = nextFooterVis
    footerTheme = currentTheme
  }

  companion object {
    private fun hostContext(host: FeedHolderHost): Context = (host as View).context
  }
}

class ToolHolder(host: FeedHolderHost) : FeedHolder(container((host as View).context), host) {
  private val title = TextView(context)
  private val summary = TextView(context)
  private val status = dot(0)
  private val output = TextView(context)
  private val outputWell = HorizontalScrollView(context)
  private var outputBg: GradientDrawable? = null
  private var boundTheme: FeedTheme? = null
  private var renderedOutput: String? = null
  private val dp10 = context.dp(10f).toFloat()

  init {
    val header = row(status, title, summary)
    (summary.layoutParams as? LinearLayout.LayoutParams)?.marginStart = context.dp(8f)
    header.setOnClickListener { row?.let { host.toggle(it, !host.isCollapsed(it)) } }
    title.typeface = SEMIBOLD
    output.typeface = Typeface.MONOSPACE
    outputWell.addView(output)
    outputWell.setPadding(context.dp(10f), context.dp(8f), context.dp(10f), context.dp(8f))
    (root as LinearLayout).addView(header)
    root.addView(outputWell, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT).apply { topMargin = context.dp(6f) })
  }

  override fun render(row: FeedRow, full: Boolean) {
    val currentTheme = theme
    val collapsed = host.isCollapsed(row)
    if (full) {
      (status.background as GradientDrawable).setColor(currentTheme.statusColor(row.string("status")))
      title.text = row.string("title")
      summary.text = row.string("summary") ?: ""
      if (boundTheme !== currentTheme) {
        title.applyText(currentTheme, currentTheme.small.first, currentTheme.small.second, currentTheme.foregroundSecondaryColor)
        summary.applyText(currentTheme, currentTheme.small.first, currentTheme.small.second, currentTheme.foregroundMutedColor)
        val bg = outputBg ?: rounded(currentTheme.mdCodeBgColor, dp10).also {
          outputBg = it
          outputWell.background = it
        }
        bg.setColor(currentTheme.mdCodeBgColor)
        output.applyText(currentTheme, currentTheme.code.first, currentTheme.code.second, currentTheme.mdCodeTextColor)
        boundTheme = currentTheme
      }
    }
    val text = row.output?.value ?: ""
    val nextVis = if (collapsed || text.isEmpty()) View.GONE else View.VISIBLE
    if (outputWell.visibility != nextVis) outputWell.visibility = nextVis
    if (nextVis == View.VISIBLE && renderedOutput != text) {
      output.text = text
      renderedOutput = text
    }
  }
}

/** Diff, plan, approval, subagent, artifact, media, status, separator and bot activity cards. */
class CardHolder(host: FeedHolderHost, private val kind: FeedKind) : FeedHolder(container((host as View).context), host) {
  private val card = LinearLayout(context).apply { orientation = LinearLayout.VERTICAL }
  private var boundTheme: FeedTheme? = null
  private var lastBoundRowId: String? = null
  private var cardBg: GradientDrawable? = null

  private val dp2 = context.dp(2f)
  private val dp6 = context.dp(6f)
  private val dp8 = context.dp(8f)
  private val dp10 = context.dp(10f)
  private val dp12 = context.dp(12f)
  private val dp14 = context.dp(14f)
  private val dp18 = context.dp(18f).toFloat()
  private val dp22 = context.dp(22f)
  private val dp40 = context.dp(40f)

  // DIFF views
  private var diffPath: TextView? = null
  private var diffAdded: TextView? = null
  private var diffRemoved: TextView? = null
  private val diffClickListener = View.OnClickListener {
    val turnId = row?.string("turnId") ?: return@OnClickListener
    emit("onOpenTurnDiff", mapOf("turnId" to turnId))
  }

  // PLAN views
  private class PlanSlot(val rowView: LinearLayout, val markView: TextView, val textView: TextView)
  private var planTitle: TextView? = null
  private val planSlots = ArrayList<PlanSlot>()

  // APPROVAL views
  private class ApprovalButtonSlot(val buttonView: TextView, val bg: GradientDrawable)
  private var approvalDot: View? = null
  private var approvalTitle: TextView? = null
  private var approvalDetail: TextView? = null
  private var approvalCommand: TextView? = null
  private var approvalCommandBg: GradientDrawable? = null
  private var approvalButtonsRow: LinearLayout? = null
  private val approvalButtonSlots = ArrayList<ApprovalButtonSlot>()
  private val approvalClickListener = View.OnClickListener { v ->
    val decision = v.tag as? String ?: return@OnClickListener
    val requestId = row?.string("requestId") ?: ""
    emit("onApprovalDecision", mapOf("requestId" to requestId, "decision" to decision))
  }

  // SUBAGENT / BOT_ACTIVITY views
  private var subDot: View? = null
  private var subTitle: TextView? = null
  private var subMachine: TextView? = null
  private var subMachineBg: GradientDrawable? = null
  private var subSteer: TextView? = null
  private var subSteerBg: GradientDrawable? = null
  private var subDetail: TextView? = null
  private val openThreadClickListener = View.OnClickListener {
    val threadId = row?.string("threadId") ?: return@OnClickListener
    emit("onOpenThread", mapOf("threadId" to threadId))
  }
  private val steerClickListener = View.OnClickListener {
    val threadId = row?.string("threadId") ?: ""
    emit("onSteer", mapOf("threadId" to threadId))
  }

  // ARTIFACT views
  private var artTitle: TextView? = null
  private var artSubtitle: TextView? = null
  private var artTemplateBtn: TextView? = null
  private var artTemplateBg: GradientDrawable? = null
  private val openArtifactClickListener = View.OnClickListener {
    val artifactId = row?.string("artifactId") ?: ""
    emit("onOpenArtifact", mapOf("artifactId" to artifactId))
  }
  private val useTemplateClickListener = View.OnClickListener {
    val templateId = row?.string("templateId") ?: return@OnClickListener
    emit("onUseArtifactTemplate", mapOf("templateId" to templateId))
  }

  // MEDIA views
  private class MediaChipSlot(val chipView: TextView, val bg: GradientDrawable)
  private var mediaScroll: HorizontalScrollView? = null
  private var mediaChips: LinearLayout? = null
  private val mediaChipSlots = ArrayList<MediaChipSlot>()
  private val openMediaClickListener = View.OnClickListener { v ->
    val itemId = v.tag as? String ?: ""
    emit("onOpenMedia", mapOf("itemId" to itemId))
  }

  // STATUS views
  private var statusText: TextView? = null

  // SEPARATOR views
  private var sepLeft: View? = null
  private var sepRight: View? = null
  private var sepLabel: TextView? = null

  init {
    (root as LinearLayout).addView(card)
    buildKindViews()
  }

  private fun buildKindViews() {
    when (kind) {
      FeedKind.DIFF -> {
        card.setPadding(dp12, dp10, dp12, dp10)
        val path = TextView(context).apply {
          typeface = Typeface.MONOSPACE
          maxLines = 1
          ellipsize = TextUtils.TruncateAt.MIDDLE
        }
        val added = TextView(context).apply { typeface = Typeface.MONOSPACE }
        val removed = TextView(context).apply { typeface = Typeface.MONOSPACE }
        val line = row(path, added, removed)
        (path.layoutParams as LinearLayout.LayoutParams).weight = 1f
        card.addView(line)
        diffPath = path
        diffAdded = added
        diffRemoved = removed
      }
      FeedKind.PLAN -> {
        val title = TextView(context).apply { typeface = SEMIBOLD }
        card.addView(title)
        planTitle = title
      }
      FeedKind.APPROVAL -> {
        card.setPadding(dp14, dp14, dp14, dp14)
        val d = dot(0)
        val title = TextView(context).apply { typeface = SEMIBOLD }
        val detail = TextView(context).apply { visibility = View.GONE }
        val cmd = TextView(context).apply {
          typeface = Typeface.MONOSPACE
          setPadding(dp10, dp8, dp10, dp8)
          visibility = View.GONE
        }
        val buttons = LinearLayout(context).apply {
          orientation = LinearLayout.HORIZONTAL
          visibility = View.GONE
        }
        card.addView(row(d, title))
        card.addView(detail)
        card.addView(cmd)
        card.addView(buttons, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT).apply {
          topMargin = dp10
        })
        approvalDot = d
        approvalTitle = title
        approvalDetail = detail
        approvalCommand = cmd
        approvalButtonsRow = buttons
      }
      FeedKind.SUBAGENT, FeedKind.BOT_ACTIVITY -> {
        card.setPadding(dp12, dp10, dp12, dp10)
        val d = dot(0)
        val title = TextView(context).apply { typeface = SEMIBOLD }
        val line = row(d, title)
        (title.layoutParams as LinearLayout.LayoutParams).weight = 1f
        if (kind == FeedKind.BOT_ACTIVITY) {
          val machine = TextView(context).apply {
            setPadding(dp6, dp2, dp6, dp2)
            visibility = View.GONE
          }
          line.addView(machine)
          subMachine = machine
        }
        if (kind == FeedKind.SUBAGENT) {
          val steer = TextView(context).apply {
            gravity = Gravity.CENTER
            typeface = SEMIBOLD
            setPadding(dp14, dp8, dp14, dp8)
            minHeight = dp40
            setOnClickListener(steerClickListener)
            visibility = View.GONE
          }
          line.addView(steer)
          subSteer = steer
        }
        val detail = TextView(context).apply { visibility = View.GONE }
        card.addView(line)
        card.addView(detail)
        subDot = d
        subTitle = title
        subDetail = detail
      }
      FeedKind.ARTIFACT -> {
        card.setPadding(dp12, dp10, dp12, dp10)
        val title = TextView(context).apply { typeface = SEMIBOLD }
        val subtitle = TextView(context).apply { visibility = View.GONE }
        val texts = LinearLayout(context).apply {
          orientation = LinearLayout.VERTICAL
          addView(title)
          addView(subtitle)
        }
        val line = row(texts)
        (texts.layoutParams as LinearLayout.LayoutParams).weight = 1f
        val tplBtn = TextView(context).apply {
          gravity = Gravity.CENTER
          typeface = SEMIBOLD
          setPadding(dp14, dp8, dp14, dp8)
          minHeight = dp40
          setOnClickListener(useTemplateClickListener)
          visibility = View.GONE
        }
        line.addView(tplBtn)
        card.addView(line)
        card.setOnClickListener(openArtifactClickListener)
        artTitle = title
        artSubtitle = subtitle
        artTemplateBtn = tplBtn
      }
      FeedKind.MEDIA -> {
        val chips = LinearLayout(context).apply { orientation = LinearLayout.HORIZONTAL }
        val scroll = HorizontalScrollView(context).apply {
          isHorizontalScrollBarEnabled = false
          addView(chips)
        }
        card.addView(scroll)
        mediaChips = chips
        mediaScroll = scroll
      }
      FeedKind.STATUS -> {
        val tv = TextView(context)
        card.addView(tv)
        statusText = tv
      }
      FeedKind.SEPARATOR -> {
        val left = View(context)
        val right = View(context)
        val label = TextView(context).apply { setPadding(dp10, 0, dp10, 0) }
        val line = LinearLayout(context).apply {
          orientation = LinearLayout.HORIZONTAL
          gravity = Gravity.CENTER_VERTICAL
        }
        line.addView(left, LinearLayout.LayoutParams(0, 1, 1f))
        line.addView(label)
        line.addView(right, LinearLayout.LayoutParams(0, 1, 1f))
        card.addView(line)
        sepLeft = left
        sepRight = right
        sepLabel = label
      }
      else -> Unit
    }
  }

  private fun ensureCardBg(fill: Int, border: Int) {
    val bg = cardBg ?: rounded(fill, dp14.toFloat(), border).also {
      cardBg = it
      card.background = it
    }
    bg.setColor(fill)
    bg.setStroke(1, border)
  }

  override fun render(row: FeedRow, full: Boolean) {
    val currentTheme = theme
    val themeChanged = boundTheme !== currentTheme
    when (kind) {
      FeedKind.DIFF -> {
        if (themeChanged) {
          ensureCardBg(currentTheme.cardColor, currentTheme.borderSubtleColor)
          diffPath!!.applyText(currentTheme, currentTheme.small.first, currentTheme.small.first + 5f, currentTheme.foregroundColor)
          diffAdded!!.applyText(currentTheme, currentTheme.small.first, currentTheme.small.first + 5f, currentTheme.statusDoneColor)
          diffRemoved!!.applyText(currentTheme, currentTheme.small.first, currentTheme.small.first + 5f, currentTheme.dangerColor)
        }
        diffPath!!.text = row.string("path")
        diffAdded!!.text = "+" + (row.fields["additions"]?.count ?: 0L)
        diffRemoved!!.text = "  −" + (row.fields["deletions"]?.count ?: 0L)
        if (row.string("turnId") != null) {
          card.setOnClickListener(diffClickListener)
        } else {
          card.setOnClickListener(null)
          card.isClickable = false
        }
      }
      FeedKind.PLAN -> {
        val titleView = planTitle!!
        if (themeChanged) {
          titleView.applyText(currentTheme, currentTheme.small.first, currentTheme.small.first + 5f, currentTheme.foregroundSecondaryColor)
        }
        titleView.text = row.string("title")
        val items = row.fields["items"]?.array ?: emptyList()
        for (i in items.indices) {
          val item = items[i]
          val slot = if (i < planSlots.size) {
            planSlots[i]
          } else {
            val markView = TextView(context).apply { minWidth = dp22 }
            val textView = TextView(context)
            val rowView = row(markView, textView)
            card.addView(rowView)
            PlanSlot(rowView, markView, textView).also { planSlots.add(it) }
          }
          val state = item["state"]?.string
          val mark = when (state) { "done" -> "✓"; "active" -> "●"; else -> "○" }
          val markColor = when (state) {
            "done" -> currentTheme.statusDoneColor
            "active" -> currentTheme.statusRunningColor
            else -> currentTheme.iconSubtleColor
          }
          val textColor = if (state == "done") currentTheme.foregroundMutedColor else currentTheme.foregroundColor
          slot.markView.applyText(currentTheme, currentTheme.body.first, currentTheme.body.first + 5f, markColor)
          slot.markView.text = mark
          slot.textView.applyText(currentTheme, currentTheme.body.first, currentTheme.body.first + 5f, textColor)
          slot.textView.text = item["text"]?.string
          if (slot.rowView.visibility != View.VISIBLE) slot.rowView.visibility = View.VISIBLE
        }
        for (i in items.size until planSlots.size) {
          val extra = planSlots[i].rowView
          if (extra.visibility != View.GONE) extra.visibility = View.GONE
        }
      }
      FeedKind.APPROVAL -> {
        if (themeChanged) {
          ensureCardBg(currentTheme.cardColor, currentTheme.borderColor)
          (approvalDot!!.background as GradientDrawable).setColor(currentTheme.warningColor)
          approvalTitle!!.applyText(currentTheme, currentTheme.body.first, currentTheme.body.first + 5f, currentTheme.foregroundColor)
          approvalDetail!!.applyText(currentTheme, currentTheme.small.first, currentTheme.small.first + 5f, currentTheme.foregroundMutedColor)
          val cmdView = approvalCommand!!
          cmdView.applyText(currentTheme, currentTheme.code.first, currentTheme.code.first + 5f, currentTheme.mdCodeTextColor)
          val cmdBg = approvalCommandBg ?: rounded(currentTheme.mdCodeBgColor, dp10.toFloat()).also {
            approvalCommandBg = it
            cmdView.background = it
          }
          cmdBg.setColor(currentTheme.mdCodeBgColor)
        }
        approvalTitle!!.text = row.string("title")
        val detail = row.string("detail")
        if (detail != null) {
          approvalDetail!!.text = detail
          if (approvalDetail!!.visibility != View.VISIBLE) approvalDetail!!.visibility = View.VISIBLE
        } else if (approvalDetail!!.visibility != View.GONE) {
          approvalDetail!!.visibility = View.GONE
        }
        val cmd = row.string("command")
        if (cmd != null) {
          approvalCommand!!.text = cmd
          if (approvalCommand!!.visibility != View.VISIBLE) approvalCommand!!.visibility = View.VISIBLE
        } else if (approvalCommand!!.visibility != View.GONE) {
          approvalCommand!!.visibility = View.GONE
        }
        val resolved = row.bool("resolved") == true
        val nextAlpha = if (resolved) 0.6f else 1f
        if (card.alpha != nextAlpha) card.alpha = nextAlpha
        val buttonsRow = approvalButtonsRow!!
        if (!resolved) {
          val decisions = row.fields["decisions"]?.array?.mapNotNull { it.string } ?: emptyList()
          val labels = row.fields["labels"]?.array?.mapNotNull { it.string } ?: emptyList()
          for (index in decisions.indices) {
            val decision = decisions[index]
            val slot = if (index < approvalButtonSlots.size) {
              approvalButtonSlots[index]
            } else {
              val bg = rounded(currentTheme.cardColor, dp18, currentTheme.borderColor)
              val btn = TextView(context).apply {
                gravity = Gravity.CENTER
                typeface = SEMIBOLD
                background = bg
                setPadding(dp14, dp8, dp14, dp8)
                minHeight = dp40
                setOnClickListener(approvalClickListener)
              }
              buttonsRow.addView(btn, LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f).apply {
                if (index > 0) marginStart = dp8
              })
              ApprovalButtonSlot(btn, bg).also { approvalButtonSlots.add(it) }
            }
            val primary = decision == "accept"
            slot.buttonView.tag = decision
            slot.buttonView.text = labels[index]
            slot.buttonView.applyText(
              currentTheme,
              currentTheme.small.first,
              currentTheme.small.second,
              if (primary) currentTheme.canvasColor else currentTheme.foregroundColor,
            )
            slot.bg.setColor(if (primary) currentTheme.foregroundColor else currentTheme.cardColor)
            if (primary) slot.bg.setStroke(0, 0) else slot.bg.setStroke(1, currentTheme.borderColor)
            if (slot.buttonView.visibility != View.VISIBLE) slot.buttonView.visibility = View.VISIBLE
          }
          for (i in decisions.size until approvalButtonSlots.size) {
            val extra = approvalButtonSlots[i].buttonView
            if (extra.visibility != View.GONE) extra.visibility = View.GONE
          }
          if (buttonsRow.visibility != View.VISIBLE) buttonsRow.visibility = View.VISIBLE
        } else if (buttonsRow.visibility != View.GONE) {
          buttonsRow.visibility = View.GONE
        }
      }
      FeedKind.SUBAGENT, FeedKind.BOT_ACTIVITY -> {
        if (themeChanged) {
          ensureCardBg(currentTheme.cardColor, currentTheme.borderSubtleColor)
          subTitle!!.applyText(currentTheme, currentTheme.body.first, currentTheme.body.first + 5f, currentTheme.foregroundColor)
          subDetail!!.applyText(currentTheme, currentTheme.small.first, currentTheme.small.first + 5f, currentTheme.foregroundMutedColor)
          subMachine?.let { m ->
            m.applyText(currentTheme, 12f, 17f, currentTheme.foregroundMutedColor)
            val mBg = subMachineBg ?: rounded(0, dp8.toFloat(), currentTheme.borderColor).also {
              subMachineBg = it
              m.background = it
            }
            mBg.setStroke(1, currentTheme.borderColor)
          }
          subSteer?.let { s ->
            s.applyText(currentTheme, currentTheme.small.first, currentTheme.small.second, currentTheme.foregroundColor)
            val sBg = subSteerBg ?: rounded(currentTheme.cardColor, dp18, currentTheme.borderColor).also {
              subSteerBg = it
              s.background = it
            }
            sBg.setColor(currentTheme.cardColor)
            sBg.setStroke(1, currentTheme.borderColor)
          }
        }
        (subDot!!.background as GradientDrawable).setColor(currentTheme.statusColor(row.string("status")))
        subTitle!!.text = row.string("title")
        subMachine?.let { m ->
          val machine = row.string("machine")
          if (machine != null) {
            m.text = machine
            if (m.visibility != View.VISIBLE) m.visibility = View.VISIBLE
          } else if (m.visibility != View.GONE) {
            m.visibility = View.GONE
          }
        }
        subSteer?.let { s ->
          val steer = row.string("steerLabel")
          if (row.bool("canSteer") == true && steer != null) {
            s.text = steer
            if (s.visibility != View.VISIBLE) s.visibility = View.VISIBLE
          } else if (s.visibility != View.GONE) {
            s.visibility = View.GONE
          }
        }
        val detail = row.string("detail")
        if (detail != null) {
          subDetail!!.text = detail
          if (subDetail!!.visibility != View.VISIBLE) subDetail!!.visibility = View.VISIBLE
        } else if (subDetail!!.visibility != View.GONE) {
          subDetail!!.visibility = View.GONE
        }
        if (row.string("threadId") != null) {
          card.setOnClickListener(openThreadClickListener)
        } else {
          card.setOnClickListener(null)
          card.isClickable = false
        }
      }
      FeedKind.ARTIFACT -> {
        if (themeChanged) {
          ensureCardBg(currentTheme.cardColor, currentTheme.borderSubtleColor)
          artTitle!!.applyText(currentTheme, currentTheme.body.first, currentTheme.body.first + 5f, currentTheme.foregroundColor)
          artSubtitle!!.applyText(currentTheme, currentTheme.small.first, currentTheme.small.first + 5f, currentTheme.foregroundMutedColor)
          val tplBtn = artTemplateBtn!!
          tplBtn.applyText(currentTheme, currentTheme.small.first, currentTheme.small.second, currentTheme.foregroundColor)
          val tplBg = artTemplateBg ?: rounded(currentTheme.cardColor, dp18, currentTheme.borderColor).also {
            artTemplateBg = it
            tplBtn.background = it
          }
          tplBg.setColor(currentTheme.cardColor)
          tplBg.setStroke(1, currentTheme.borderColor)
        }
        artTitle!!.text = row.string("title")
        val subtitle = row.string("subtitle")
        if (subtitle != null) {
          artSubtitle!!.text = subtitle
          if (artSubtitle!!.visibility != View.VISIBLE) artSubtitle!!.visibility = View.VISIBLE
        } else if (artSubtitle!!.visibility != View.GONE) {
          artSubtitle!!.visibility = View.GONE
        }
        val templateId = row.string("templateId")
        val templateLabel = row.string("templateLabel")
        if (templateId != null && templateLabel != null) {
          artTemplateBtn!!.text = templateLabel
          if (artTemplateBtn!!.visibility != View.VISIBLE) artTemplateBtn!!.visibility = View.VISIBLE
        } else if (artTemplateBtn!!.visibility != View.GONE) {
          artTemplateBtn!!.visibility = View.GONE
        }
      }
      FeedKind.MEDIA -> {
        if (lastBoundRowId != row.id) {
          mediaScroll!!.scrollTo(0, 0)
        }
        if (themeChanged) {
          for (i in mediaChipSlots.indices) {
            val slot = mediaChipSlots[i]
            slot.chipView.applyText(currentTheme, currentTheme.small.first, currentTheme.small.first + 5f, currentTheme.foregroundColor)
            slot.bg.setColor(currentTheme.cardColor)
            slot.bg.setStroke(1, currentTheme.borderSubtleColor)
          }
        }
        val chips = mediaChips!!
        val items = row.fields["items"]?.array ?: emptyList()
        for (i in items.indices) {
          val item = items[i]
          val slot = if (i < mediaChipSlots.size) {
            mediaChipSlots[i]
          } else {
            val bg = rounded(currentTheme.cardColor, dp12.toFloat(), currentTheme.borderSubtleColor)
            val tv = TextView(context).apply {
              background = bg
              setPadding(dp10, dp8, dp12, dp8)
              setOnClickListener(openMediaClickListener)
            }
            chips.addView(tv, LinearLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT).apply {
              marginEnd = dp8
            })
            tv.applyText(currentTheme, currentTheme.small.first, currentTheme.small.first + 5f, currentTheme.foregroundColor)
            MediaChipSlot(tv, bg).also { mediaChipSlots.add(it) }
          }
          val itemId = item["id"]?.string ?: ""
          val mark = when (item["kind"]?.string) { "image" -> "▧ "; "video" -> "▶ "; else -> "▤ " }
          slot.chipView.tag = itemId
          slot.chipView.text = mark + (item["label"]?.string ?: "")
          if (slot.chipView.visibility != View.VISIBLE) slot.chipView.visibility = View.VISIBLE
        }
        for (i in items.size until mediaChipSlots.size) {
          val extra = mediaChipSlots[i].chipView
          if (extra.visibility != View.GONE) extra.visibility = View.GONE
        }
      }
      FeedKind.STATUS -> {
        val tone = row.string("tone")
        val color = when (tone) {
          "danger" -> currentTheme.dangerColor
          "warning" -> currentTheme.warningColor
          else -> currentTheme.foregroundMutedColor
        }
        val mark = when (tone) { "danger" -> "⊘  "; "warning" -> "⚠︎  "; else -> "ⓘ  " }
        val tv = statusText!!
        tv.applyText(currentTheme, currentTheme.small.first, currentTheme.small.first + 5f, color)
        tv.text = mark + (row.text?.value ?: "")
      }
      FeedKind.SEPARATOR -> {
        if (themeChanged) {
          sepLeft!!.setBackgroundColor(currentTheme.separatorColor)
          sepRight!!.setBackgroundColor(currentTheme.separatorColor)
          sepLabel!!.applyText(currentTheme, 12f, 17f, currentTheme.foregroundMutedColor)
        }
        sepLabel!!.text = row.string("label")
      }
      else -> Unit
    }
    boundTheme = currentTheme
    lastBoundRowId = row.id
  }
}

/** Hosts the pooled WebView for one row at the row's height, or the restore control after eviction. */
class WebViewHolder(host: FeedHolderHost) : FeedHolder(container((host as View).context), host) {
  private val frame = FrameLayout(context)
  private val restore = TextView(context)
  private var frameBg: GradientDrawable? = null
  private var boundTheme: FeedTheme? = null
  private val dp12 = context.dp(12f).toFloat()

  init {
    frame.clipToOutline = true
    restore.gravity = Gravity.CENTER
    restore.setOnClickListener { attach() }
    frame.addView(restore, FrameLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT, Gravity.CENTER))
    (root as LinearLayout).addView(frame, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, context.dp(120f)))
  }

  override fun render(row: FeedRow, full: Boolean) {
    val currentTheme = theme
    val nextHeight = context.dp((row.fields["height"]?.number ?: 120.0).toFloat())
    if (frame.layoutParams.height != nextHeight) {
      frame.layoutParams.height = nextHeight
      frame.requestLayout()
    }
    if (boundTheme !== currentTheme) {
      val bg = frameBg ?: rounded(currentTheme.cardColor, dp12, currentTheme.borderSubtleColor).also {
        frameBg = it
        frame.background = it
      }
      bg.setColor(currentTheme.cardColor)
      bg.setStroke(1, currentTheme.borderSubtleColor)
      restore.applyText(currentTheme, currentTheme.small.first, currentTheme.small.second, currentTheme.foregroundSecondaryColor)
      boundTheme = currentTheme
    }
    restore.text = "↻  " + (row.string("restoreLabel") ?: "")
    if (root.isAttachedToWindow) attach() else showRestore()
  }

  fun syncSlot() {
    if (rowId !in host.webViews.liveRowIds || restore.visibility == View.VISIBLE) attach()
  }

  fun attach() {
    val current = row ?: return
    val view = host.webViews.acquire(current)
    if (view == null) { showRestore(); return }
    if (view.parent !== frame) {
      (view.parent as? ViewGroup)?.removeView(view)
      frame.addView(view, 0, FrameLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT))
    }
    restore.visibility = View.GONE
  }

  fun showRestore() {
    for (index in frame.childCount - 1 downTo 0) {
      val child = frame.getChildAt(index)
      if (child !== restore) frame.removeViewAt(index)
    }
    restore.visibility = View.VISIBLE
  }

  val rowId: String? get() = row?.id
}

/** A user bubble: wraps its text, never wider than 82% of the row (same as iOS). */
class FeedBubble(context: Context) : FrameLayout(context) {
  override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
    val max = (View.MeasureSpec.getSize(widthMeasureSpec) * 0.82f).toInt()
    super.onMeasure(View.MeasureSpec.makeMeasureSpec(max, View.MeasureSpec.AT_MOST), heightMeasureSpec)
  }
}
