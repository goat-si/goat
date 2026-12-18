package expo.modules.goatthreadfeed

import android.content.Context
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.Rect
import android.graphics.RectF
import android.os.Handler
import android.os.Looper
import android.text.SpannableString
import android.text.Spanned
import android.text.style.ReplacementSpan
import android.util.LruCache
import android.widget.HorizontalScrollView
import android.widget.TextView
import io.ratex.RaTeXEngine
import io.ratex.RaTeXFontLoader
import io.ratex.RaTeXRenderer
import java.lang.ref.WeakReference
import java.util.concurrent.Executor
import java.util.concurrent.Executors
import kotlin.math.ceil

internal fun String.isDisplayMath() = startsWith("$$") || startsWith("\\[")

internal data class FormulaKey(
  val tex: String, val display: Boolean, val width: Int, val size: Float, val ink: Int,
)

internal data class FormulaImage(val pixels: Bitmap?, val width: Float, val height: Float, val baseline: Float)

/** One active job. The main thread owns the bounded queue and checks visibility again before dispatch. */
internal class FeedMath(
  private val worker: Executor,
  private val rasterize: (Context, FormulaKey) -> FormulaImage,
) {
  companion object {
    val shared by lazy { FeedMath(Executors.newSingleThreadExecutor(), ::renderFormula) }
  }
  private val cache = object : LruCache<FormulaKey, FormulaImage>(8 * 1024 * 1024) {
    override fun sizeOf(key: FormulaKey, value: FormulaImage) = (value.pixels?.allocationByteCount ?: 0) + 512 + key.tex.length * 2
  }
  private val pending = LinkedHashMap<FormulaKey, MutableSet<FeedMathSpan>>()
  private val main = Handler(Looper.getMainLooper())

  fun trimMemory() { cache.evictAll() }

  fun image(key: FormulaKey, target: FeedMathSpan): FormulaImage? {
    cache.get(key)?.let { return it }
    val view = target.current() ?: return null
    val waiters = pending[key]
    if (waiters != null) {
      waiters.removeAll { it.current() == null }
      if (waiters.size < 64) waiters.add(target) else view.postInvalidateOnAnimation()
    } else if (pending.size < 64) {
      pending[key] = mutableSetOf(target)
      if (pending.size == 1) next()
    } else view.postInvalidateOnAnimation()
    return null
  }

  private fun next() {
    while (pending.isNotEmpty()) {
      val (key, targets) = pending.entries.first()
      val context = targets.firstNotNullOfOrNull { it.current()?.context?.applicationContext }
      if (context == null) {
        pending.remove(key)
        continue
      }
      worker.execute {
        val result = rasterize(context, key)
        main.post {
          cache.put(key, result)
          pending.remove(key)?.forEach { it.current()?.invalidate() }
          next()
        }
      }
      return
    }
  }
}

private fun renderFormula(context: Context, key: FormulaKey): FormulaImage {
  val failed = FormulaImage(null, 0f, 0f, 0f)
  return try {
    RaTeXFontLoader.ensureLoaded(context)
    val list = RaTeXEngine.parseBlocking(key.tex, displayMode = key.display, color = key.ink)
    val renderer = RaTeXRenderer(list, key.size) { RaTeXFontLoader.getTypeface(it) }
    val w = renderer.widthPx
    val h = renderer.totalHeightPx
    if (!w.isFinite() || !h.isFinite() || w <= 0 || h <= 0 || !renderer.heightPx.isFinite()) return failed
    val scale = minOf(1f, key.width / w, 4096f / w, 512f / h)
    val bitmap = Bitmap.createBitmap(ceil(w * scale).toInt().coerceAtLeast(1),
      ceil(h * scale).toInt().coerceAtLeast(1), Bitmap.Config.ARGB_8888)
    renderer.draw(Canvas(bitmap).apply { scale(scale, scale) })
    FormulaImage(bitmap, w * scale, h * scale, renderer.heightPx * scale)
  } catch (_: Exception) {
    // Invalid TeX is a negative cache entry. Draw the original source in the reserved box.
    failed
  }
}

private val command = Regex("""\\(?:text|mathbf|mathrm|mathit|frac)|[{}^_]|\\[a-zA-Z]+""")

/** Immutable metrics. The actual span instance is the block's content generation, even on same-row reuse. */
internal class FeedMathSpan(source: String, owner: TextView, parent: FeedMarkdownBlocks, private val standalone: Boolean) : ReplacementSpan() {
  private val view = WeakReference(owner)
  private val blocks = WeakReference(parent)
  private val row = parent.boundRow
  private val display = source.isDisplayMath()
  private val delimiter = if (source.startsWith("\\") || display) 2 else 1
  private val tex = source.substring(delimiter, source.length - delimiter).trim()
  private val size = owner.textSize
  private val literal = source.replace('\n', ' ')
  private val width = if (standalone) ceil(owner.paint.measureText(literal)).toInt().coerceIn(1, 4096)
    else ceil(owner.paint.measureText(command.replace(tex) { if (it.value.length > 1 && it.value != "\\text" &&
      it.value != "\\mathbf" && it.value != "\\frac" && it.value != "\\mathrm" && it.value != "\\mathit") "M" else "" }) + size * 0.4f)
      .toInt().coerceIn(1, ceil(size * 14).toInt())
  private val ascent = ceil(size * if (standalone) 1.9f else 0.96f).toInt()
  private val descent = ceil(size * if (standalone) 1.4f else 0.34f).toInt()
  private val key = FormulaKey(tex, display, width, size, owner.currentTextColor)
  private val destination = RectF()
  private val visible = Rect()

  internal fun current(): TextView? {
    val target = view.get() ?: return null
    val parent = blocks.get() ?: return null
    val content = target.text as? Spanned ?: return null
    return target.takeIf { parent.boundRow == row && content.getSpanStart(this) >= 0 && it.isShown && it.isAttachedToWindow && it.getLocalVisibleRect(visible) }
  }

  override fun getSize(paint: Paint, text: CharSequence?, start: Int, end: Int, fm: Paint.FontMetricsInt?): Int {
    fm?.apply {
      top = -this@FeedMathSpan.ascent
      ascent = top
      bottom = this@FeedMathSpan.descent
      descent = bottom
    }
    return width
  }

  override fun draw(canvas: Canvas, text: CharSequence?, start: Int, end: Int, x: Float, top: Int, y: Int, bottom: Int, paint: Paint) {
    val image = FeedMath.shared.image(key, this)
    if (image?.pixels == null) {
      val scale = minOf(1f, width / paint.measureText(literal).coerceAtLeast(1f))
      canvas.save()
      canvas.scale(scale, scale, x, y.toFloat())
      canvas.drawText(literal, x, y.toFloat(), paint)
      canvas.restore()
      return
    }
    val scale = minOf(1f, ascent / image.baseline.coerceAtLeast(1f), descent / (image.height - image.baseline).coerceAtLeast(1f))
    val left = x + if (standalone) 0f else (width - image.width * scale) / 2
    val above = y - image.baseline * scale
    destination.set(left, above, left + image.width * scale, above + image.height * scale)
    canvas.drawBitmap(image.pixels, null, destination, paint)
  }
}

internal class FeedFormulaView(context: Context) : HorizontalScrollView(context) {
  private val label = TextView(context).apply { setTextIsSelectable(true); setSingleLine(true) }
  init { addView(label) }

  fun bind(source: String, theme: FeedTheme, palette: MarkdownPalette, parent: FeedMarkdownBlocks) {
    label.applyText(theme, theme.body.first, theme.body.second, palette.body)
    label.text = SpannableString(source).apply {
      setSpan(FeedMathSpan(source, label, parent, true), 0, length, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)
    }
    scrollTo(0, 0)
  }
}
