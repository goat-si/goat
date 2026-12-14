package expo.modules.goatthreadfeed

import android.content.Context
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.text.SpannableStringBuilder
import android.text.Spanned
import android.text.TextPaint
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
}

internal fun Context.dp(value: Float): Int = TypedValue.applyDimension(TypedValue.COMPLEX_UNIT_DIP, value, resources.displayMetrics).toInt()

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

private class FeedLinkSpan(private val color: Int, private val onTap: () -> Unit) : ClickableSpan() {
  override fun onClick(widget: View) = onTap()
  override fun updateDrawState(paint: TextPaint) {
    paint.color = color
    paint.isUnderlineText = false
  }
}

internal val SEMIBOLD: Typeface = Typeface.create("sans-serif-medium", Typeface.NORMAL)

internal fun TextView.applyText(theme: FeedTheme, size: Float, line: Float, color: Int) {
  setTextSize(TypedValue.COMPLEX_UNIT_SP, size)
  setTextColor(color)
  val metrics = paint.fontMetricsInt
  val natural = metrics.descent - metrics.ascent
  val wanted = TypedValue.applyDimension(TypedValue.COMPLEX_UNIT_SP, line, resources.displayMetrics)
  setLineSpacing(maxOf(0f, wanted - natural), 1f)
}

/** Colors one markdown surface draws with (assistant prose, user bubble, reasoning). */
data class MarkdownPalette(val body: Int, val strong: Int, val link: Int, val codeText: Int, val codeBackground: Int,
                           val quoteBackground: Int, val quoteBorder: Int, val rule: Int) {
  companion object {
    fun assistant(t: FeedTheme) = MarkdownPalette(t.color("mdBody"), t.color("mdStrong"), t.color("mdLink"), t.color("mdCodeText"),
      t.color("mdCodeBg"), t.color("mdBlockquoteBg"), t.color("mdBlockquoteBorder"), t.color("mdHr"))
    fun user(t: FeedTheme) = assistant(t).copy(body = t.color("userBubbleForeground"), strong = t.color("userBubbleForeground"),
      codeText = t.color("userBubbleForegroundMuted"))
    fun muted(t: FeedTheme) = assistant(t).copy(body = t.color("foregroundMuted"), strong = t.color("foregroundSecondary"))
  }
}

/** Renders markdown blocks; a streaming append restyles only the blocks that changed. */
class FeedMarkdownBlocks(context: Context) : LinearLayout(context) {
  private var rendered: List<MarkdownBlock> = emptyList()
  var onLink: ((String, Boolean) -> Unit)? = null
  var onCopyCode: ((String) -> Unit)? = null

  init { orientation = VERTICAL }

  fun render(blocks: List<MarkdownBlock>, theme: FeedTheme, palette: MarkdownPalette, unchangedPrefix: Int, force: Boolean) {
    val skip = if (force) 0 else minOf(unchangedPrefix, rendered.size, childCount, blocks.size)
    for (index in skip until blocks.size) {
      val block = blocks[index]
      if (!force && index < rendered.size && index < childCount && rendered[index] == block) continue
      style(viewFor(index, block), block, theme, palette)
    }
    while (childCount > blocks.size) removeViewAt(childCount - 1)
    rendered = blocks
  }

  private fun viewFor(index: Int, block: MarkdownBlock): View {
    val wantsCode = block is MarkdownBlock.Code
    val wantsRule = block === MarkdownBlock.Rule
    if (index < childCount) {
      val existing = getChildAt(index)
      val fits = when {
        wantsCode -> existing is HorizontalScrollView
        wantsRule -> existing.tag == "rule"
        else -> existing is TextView
      }
      if (fits) return existing
      removeViewAt(index)
    }
    val view: View = when {
      wantsCode -> HorizontalScrollView(context).apply {
        isHorizontalScrollBarEnabled = false
        addView(TextView(context).apply { typeface = Typeface.MONOSPACE; setTextIsSelectable(true) })
      }
      wantsRule -> View(context).apply { tag = "rule" }
      else -> FeedLinkTextView(context)
    }
    val params = LayoutParams(LayoutParams.MATCH_PARENT, if (wantsRule) 1 else LayoutParams.WRAP_CONTENT)
    params.topMargin = if (index == 0) 0 else context.dp(8f)
    addView(view, minOf(index, childCount), params)
    return view
  }

  private fun runs(runs: List<MarkdownRun>, palette: MarkdownPalette, out: SpannableStringBuilder, heading: Boolean = false) {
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
        MarkdownRun.Kind.TEXT -> if (run.bold) out.setSpan(ForegroundColorSpan(palette.strong), start, end, flags)
        MarkdownRun.Kind.CODE -> {
          out.setSpan(ForegroundColorSpan(palette.codeText), start, end, flags)
          out.setSpan(BackgroundColorSpan(palette.codeBackground), start, end, flags)
        }
        MarkdownRun.Kind.LINK, MarkdownRun.Kind.IMAGE -> {
          val url = run.url ?: ""
          val image = run.kind == MarkdownRun.Kind.IMAGE
          out.setSpan(FeedLinkSpan(palette.link) { onLink?.invoke(url, image) }, start, end, flags)
        }
      }
    }
  }

  private fun style(view: View, block: MarkdownBlock, theme: FeedTheme, palette: MarkdownPalette) {
    if (block is MarkdownBlock.Code && view is HorizontalScrollView) {
      val code = view.getChildAt(0) as TextView
      view.background = rounded(palette.codeBackground, context.dp(10f).toFloat(), theme.color("borderSubtle"))
      view.setPadding(context.dp(12f), context.dp(10f), context.dp(12f), context.dp(10f))
      code.text = block.code.ifEmpty { " " }
      code.applyText(theme, theme.code.first, theme.code.second, palette.codeText)
      view.setOnLongClickListener { onCopyCode?.invoke(block.code); true }
      return
    }
    if (block === MarkdownBlock.Rule) { view.setBackgroundColor(palette.rule); return }
    val text = view as? TextView ?: return
    val out = SpannableStringBuilder()
    var size = theme.body.first
    var line = theme.body.second
    text.background = null
    text.setPadding(0, 0, 0, 0)
    when (block) {
      is MarkdownBlock.Paragraph -> runs(block.runs, palette, out)
      is MarkdownBlock.Heading -> {
        size = theme.headings[(block.level - 1).coerceIn(0, 5)]
        line = Math.ceil(size * 1.3).toFloat()
        runs(block.runs, palette, out, heading = true)
      }
      is MarkdownBlock.Quote -> {
        text.background = rounded(palette.quoteBackground, context.dp(8f).toFloat(), palette.quoteBorder)
        text.setPadding(context.dp(10f), context.dp(8f), context.dp(10f), context.dp(8f))
        runs(block.runs, palette, out)
      }
      is MarkdownBlock.ListBlock -> block.items.forEachIndexed { index, item ->
        out.append(if (block.ordered) (block.start + index).toString() + ".  " else "•  ")
        runs(item, palette, out)
        if (index < block.items.size - 1) out.append("\n")
      }
      else -> Unit
    }
    text.applyText(theme, size, line, palette.body)
    text.text = out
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
    applyText(theme, theme.small.first, theme.small.second, if (primary) theme.color("canvas") else theme.color("foreground"))
    background = rounded(if (primary) theme.color("foreground") else theme.color("card"), context.dp(18f).toFloat(),
      if (primary) null else theme.color("border"))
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
  /** Meta text and action buttons under user and assistant messages. */
  private val footer = LinearLayout(context).apply {
    orientation = LinearLayout.HORIZONTAL
    gravity = Gravity.CENTER_VERTICAL
  }
  private var footerKey: String? = null

  init {
    val shell = root as LinearLayout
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
      shell.addView(footer, LinearLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT))
    }
  }

  override fun render(row: FeedRow, full: Boolean) {
    val collapsed = kind == FeedKind.REASONING && host.isCollapsed(row)
    if (kind == FeedKind.REASONING) {
      header.text = (if (collapsed) "›  " else "⌄  ") + (row.string("label") ?: "")
      header.applyText(theme, theme.small.first, theme.small.second, theme.color("foregroundMuted"))
      body.visibility = if (collapsed) View.GONE else View.VISIBLE
      if (collapsed) return
    }
    if (kind == FeedKind.USER) {
      bubble.background = rounded(theme.color("userBubble"), context.dp(18f).toFloat())
      bubble.alpha = if (row.bool("pending") == true) 0.6f else 1f
    }
    body.onLink = linkHandler()
    body.onCopyCode = { code -> emit("onCopyCode", mapOf("code" to code)) }
    val palette = when (kind) {
      FeedKind.USER -> MarkdownPalette.user(theme)
      FeedKind.REASONING -> MarkdownPalette.muted(theme)
      else -> MarkdownPalette.assistant(theme)
    }
    val (blocks, prefix) = host.markdown(row.id, row.text?.value ?: "")
    val same = !full && renderedRowId == row.id
    body.render(blocks, theme, palette, if (same) prefix else 0, force = !same)
    renderedRowId = row.id
    if (kind == FeedKind.USER || kind == FeedKind.ASSISTANT) renderFooter(row, full)
  }

  private fun renderFooter(row: FeedRow, full: Boolean) {
    val actions = row.fields["actions"]?.array ?: emptyList()
    val meta = row.string("meta")
    val key = row.id + "|" + meta + "|" + actions.joinToString(",") { (it["id"]?.string ?: "") + ":" + (it["label"]?.string ?: "") }
    // Streamed tokens rebind the row; the footer only changes with its own fields (or a full rebind).
    if (!full && key == footerKey) return
    footerKey = key
    footer.removeAllViews()
    for (action in actions) {
      val id = action["id"]?.string ?: continue
      val label = action["label"]?.string ?: continue
      footer.addView(TextView(context).apply {
        text = label
        contentDescription = label
        applyText(theme, theme.small.first - 2f, theme.small.second, theme.color("iconSubtle"))
        setPadding(context.dp(6f), context.dp(6f), context.dp(6f), context.dp(6f))
        isClickable = true
        setOnClickListener { emit("onRowAction", mapOf("actionId" to id)) }
      })
    }
    if (!meta.isNullOrEmpty()) {
      footer.addView(TextView(context).apply {
        text = meta
        applyText(theme, theme.small.first - 2f, theme.small.second, theme.color("foregroundSecondary"))
        setPadding(context.dp(4f), context.dp(6f), context.dp(4f), context.dp(6f))
      })
    }
    footer.visibility = if (footer.childCount == 0) View.GONE else View.VISIBLE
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

  init {
    val header = row(status, title, summary)
    (summary.layoutParams as? LinearLayout.LayoutParams)?.marginStart = context.dp(8f)
    header.setOnClickListener { row?.let { host.toggle(it, !host.isCollapsed(it)) } }
    output.typeface = Typeface.MONOSPACE
    outputWell.addView(output)
    outputWell.setPadding(context.dp(10f), context.dp(8f), context.dp(10f), context.dp(8f))
    (root as LinearLayout).addView(header)
    root.addView(outputWell, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT).apply { topMargin = context.dp(6f) })
  }

  override fun render(row: FeedRow, full: Boolean) {
    val collapsed = host.isCollapsed(row)
    if (full) {
      (status.background as GradientDrawable).setColor(theme.statusColor(row.string("status")))
      title.text = row.string("title")
      title.applyText(theme, theme.small.first, theme.small.second, theme.color("foregroundSecondary"))
      title.typeface = SEMIBOLD
      summary.text = row.string("summary") ?: ""
      summary.applyText(theme, theme.small.first, theme.small.second, theme.color("foregroundMuted"))
      outputWell.background = rounded(theme.color("mdCodeBg"), context.dp(10f).toFloat())
      output.applyText(theme, theme.code.first, theme.code.second, theme.color("mdCodeText"))
    }
    val text = row.output?.value ?: ""
    outputWell.visibility = if (collapsed || text.isEmpty()) View.GONE else View.VISIBLE
    if (outputWell.visibility == View.VISIBLE) output.text = text
  }
}

/** Diff, plan, approval, subagent, artifact, media, status, separator and bot activity cards. */
class CardHolder(host: FeedHolderHost, private val kind: FeedKind) : FeedHolder(container((host as View).context), host) {
  private val card = LinearLayout(context).apply { orientation = LinearLayout.VERTICAL }

  init { (root as LinearLayout).addView(card) }

  override fun render(row: FeedRow, full: Boolean) {
    card.removeAllViews()
    card.background = null
    card.setPadding(0, 0, 0, 0)
    card.setOnClickListener(null)
    val radius = context.dp(14f).toFloat()
    fun boxed() {
      card.background = rounded(theme.color("card"), radius, theme.color("borderSubtle"))
      card.setPadding(context.dp(12f), context.dp(10f), context.dp(12f), context.dp(10f))
    }
    when (kind) {
      FeedKind.DIFF -> {
        boxed()
        val path = label(theme.small.first, theme.color("foreground")).apply { typeface = Typeface.MONOSPACE; text = row.string("path"); maxLines = 1; ellipsize = android.text.TextUtils.TruncateAt.MIDDLE }
        val added = label(theme.small.first, theme.color("statusDone")).apply { typeface = Typeface.MONOSPACE; text = "+" + (row.fields["additions"]?.count ?: 0L) }
        val removed = label(theme.small.first, theme.color("danger")).apply { typeface = Typeface.MONOSPACE; text = "  −" + (row.fields["deletions"]?.count ?: 0L) }
        card.addView(row(path, added, removed).apply { (path.layoutParams as LinearLayout.LayoutParams).weight = 1f })
        row.string("turnId")?.let { turnId -> card.setOnClickListener { emit("onOpenTurnDiff", mapOf("turnId" to turnId)) } }
      }
      FeedKind.PLAN -> {
        card.addView(label(theme.small.first, theme.color("foregroundSecondary"), semibold = true).apply { text = row.string("title") })
        for (item in row.fields["items"]?.array ?: emptyList()) {
          val state = item["state"]?.string
          val mark = when (state) { "done" -> "✓"; "active" -> "●"; else -> "○" }
          val color = when (state) { "done" -> theme.color("statusDone"); "active" -> theme.color("statusRunning"); else -> theme.color("iconSubtle") }
          val text = label(theme.body.first, if (state == "done") theme.color("foregroundMuted") else theme.color("foreground")).apply { this.text = item["text"]?.string }
          card.addView(row(label(theme.body.first, color).apply { this.text = mark; minWidth = context.dp(22f) }, text))
        }
      }
      FeedKind.APPROVAL -> {
        card.background = rounded(theme.color("card"), radius, theme.color("border"))
        card.setPadding(context.dp(14f), context.dp(14f), context.dp(14f), context.dp(14f))
        card.addView(row(dot(theme.color("warning")), label(theme.body.first, theme.color("foreground"), semibold = true).apply { text = row.string("title") }))
        row.string("detail")?.let { card.addView(label(theme.small.first, theme.color("foregroundMuted")).apply { text = it }) }
        row.string("command")?.let {
          card.addView(label(theme.code.first, theme.color("mdCodeText")).apply {
            text = it
            typeface = Typeface.MONOSPACE
            background = rounded(theme.color("mdCodeBg"), context.dp(10f).toFloat())
            setPadding(context.dp(10f), context.dp(8f), context.dp(10f), context.dp(8f))
          })
        }
        card.alpha = if (row.bool("resolved") == true) 0.6f else 1f
        if (row.bool("resolved") != true) {
          val decisions = row.fields["decisions"]?.array?.mapNotNull { it.string } ?: emptyList()
          val labels = row.fields["labels"]?.array?.mapNotNull { it.string } ?: emptyList()
          val requestId = row.string("requestId") ?: ""
          val buttons = LinearLayout(context).apply { orientation = LinearLayout.HORIZONTAL }
          decisions.forEachIndexed { index, decision ->
            val button = button(labels[index], decision == "accept") {
              emit("onApprovalDecision", mapOf("requestId" to requestId, "decision" to decision))
            }
            buttons.addView(button, LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f).apply { if (index > 0) marginStart = context.dp(8f) })
          }
          card.addView(buttons, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT).apply { topMargin = context.dp(10f) })
        }
      }
      FeedKind.SUBAGENT, FeedKind.BOT_ACTIVITY -> {
        boxed()
        val title = label(theme.body.first, theme.color("foreground"), semibold = true).apply { text = row.string("title") }
        val line = row(dot(theme.statusColor(row.string("status"))), title)
        (title.layoutParams as LinearLayout.LayoutParams).weight = 1f
        if (kind == FeedKind.BOT_ACTIVITY) row.string("machine")?.let {
          line.addView(label(12f, theme.color("foregroundMuted")).apply {
            text = it
            background = rounded(0, context.dp(8f).toFloat(), theme.color("border"))
            setPadding(context.dp(6f), context.dp(2f), context.dp(6f), context.dp(2f))
          })
        }
        val steer = row.string("steerLabel")
        if (kind == FeedKind.SUBAGENT && row.bool("canSteer") == true && steer != null) {
          val threadId = row.string("threadId") ?: ""
          line.addView(button(steer, false) { emit("onSteer", mapOf("threadId" to threadId)) })
        }
        card.addView(line)
        row.string("detail")?.let { card.addView(label(theme.small.first, theme.color("foregroundMuted")).apply { text = it }) }
        val threadId = row.string("threadId")
        if (threadId != null) card.setOnClickListener { emit("onOpenThread", mapOf("threadId" to threadId)) }
      }
      FeedKind.ARTIFACT -> {
        boxed()
        val texts = LinearLayout(context).apply { orientation = LinearLayout.VERTICAL }
        texts.addView(label(theme.body.first, theme.color("foreground"), semibold = true).apply { text = row.string("title") })
        row.string("subtitle")?.let { texts.addView(label(theme.small.first, theme.color("foregroundMuted")).apply { text = it }) }
        val line = row(texts)
        (texts.layoutParams as LinearLayout.LayoutParams).weight = 1f
        val templateId = row.string("templateId")
        val templateLabel = row.string("templateLabel")
        if (templateId != null && templateLabel != null) {
          line.addView(button(templateLabel, false) { emit("onUseArtifactTemplate", mapOf("templateId" to templateId)) })
        }
        card.addView(line)
        val artifactId = row.string("artifactId") ?: ""
        card.setOnClickListener { emit("onOpenArtifact", mapOf("artifactId" to artifactId)) }
      }
      FeedKind.MEDIA -> {
        val chips = LinearLayout(context).apply { orientation = LinearLayout.HORIZONTAL }
        for (item in row.fields["items"]?.array ?: emptyList()) {
          val itemId = item["id"]?.string ?: ""
          val mark = when (item["kind"]?.string) { "image" -> "▧ "; "video" -> "▶ "; else -> "▤ " }
          chips.addView(label(theme.small.first, theme.color("foreground")).apply {
            text = mark + (item["label"]?.string ?: "")
            background = rounded(theme.color("card"), context.dp(12f).toFloat(), theme.color("borderSubtle"))
            setPadding(context.dp(10f), context.dp(8f), context.dp(12f), context.dp(8f))
            setOnClickListener { emit("onOpenMedia", mapOf("itemId" to itemId)) }
          }, LinearLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT).apply { marginEnd = context.dp(8f) })
        }
        card.addView(HorizontalScrollView(context).apply { isHorizontalScrollBarEnabled = false; addView(chips) })
      }
      FeedKind.STATUS -> {
        val tone = row.string("tone")
        val color = when (tone) { "danger" -> theme.color("danger"); "warning" -> theme.color("warning"); else -> theme.color("foregroundMuted") }
        val mark = when (tone) { "danger" -> "⊘  "; "warning" -> "⚠︎  "; else -> "ⓘ  " }
        card.addView(label(theme.small.first, color).apply { text = mark + (row.text?.value ?: "") })
      }
      FeedKind.SEPARATOR -> {
        val left = View(context).apply { setBackgroundColor(theme.color("separator")) }
        val right = View(context).apply { setBackgroundColor(theme.color("separator")) }
        val text = label(12f, theme.color("foregroundMuted")).apply { this.text = row.string("label"); setPadding(context.dp(10f), 0, context.dp(10f), 0) }
        val line = LinearLayout(context).apply { orientation = LinearLayout.HORIZONTAL; gravity = Gravity.CENTER_VERTICAL }
        line.addView(left, LinearLayout.LayoutParams(0, 1, 1f))
        line.addView(text)
        line.addView(right, LinearLayout.LayoutParams(0, 1, 1f))
        card.addView(line)
      }
      else -> Unit
    }
  }
}

/** Hosts the pooled WebView for one row at the row's height, or the restore control after eviction. */
class WebViewHolder(host: FeedHolderHost) : FeedHolder(container((host as View).context), host) {
  private val frame = FrameLayout(context)
  private val restore = TextView(context)

  init {
    frame.clipToOutline = true
    restore.gravity = Gravity.CENTER
    restore.setOnClickListener { attach() }
    frame.addView(restore, FrameLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT, Gravity.CENTER))
    (root as LinearLayout).addView(frame, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, context.dp(120f)))
  }

  override fun render(row: FeedRow, full: Boolean) {
    frame.layoutParams.height = context.dp((row.fields["height"]?.number ?: 120.0).toFloat())
    frame.background = rounded(theme.color("card"), context.dp(12f).toFloat(), theme.color("borderSubtle"))
    restore.text = "↻  " + (row.string("restoreLabel") ?: "")
    restore.applyText(theme, theme.small.first, theme.small.second, theme.color("foregroundSecondary"))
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
