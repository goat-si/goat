package expo.modules.goatcomposereditor

import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.Path
import android.graphics.PorterDuff
import android.graphics.PorterDuffColorFilter
import android.graphics.RectF
import android.graphics.Typeface
import android.text.TextPaint
import android.text.TextUtils
import kotlin.math.ceil
import kotlin.math.max
import kotlin.math.min
import kotlin.math.round

class GoatContextChip(
  content: Content,
  fontSize: Float,
  private val color: Int,
  maximumWidth: Float,
  density: Float
) {
  data class BotAvatarEllipse(
    val cx: Float,
    val cy: Float,
    val rx: Float,
    val ry: Float
  )

  data class BotAvatarEye(
    val cx: Float,
    val cy: Float,
    val rx: Float,
    val ry: Float,
    val rotateDeg: Float
  )

  data class BotAvatar(
    val kind: String,
    val crop: String = "circle",
    val viewBox: List<Float> = emptyList(),
    val bodyPaths: List<String> = emptyList(),
    val bodyEllipses: List<BotAvatarEllipse> = emptyList(),
    val eyes: List<BotAvatarEye> = emptyList(),
    val bodyFill: String = "",
    val eyesFill: String = "",
    val glyph: String = "",
    val badgeFill: String = "",
    val badgeTextFill: String = ""
  )

  /** What the chip says: its name, the size beside it, and the glyph that leads it. */
  data class Content(
    val label: String,
    val detail: String = "",
    val iconUri: String = "",
    val tintsIcon: Boolean = false,
    val botAvatar: BotAvatar? = null
  )

  private val paint = TextPaint(Paint.ANTI_ALIAS_FLAG).apply {
    textSize = fontSize
    typeface = Typeface.create("sans-serif-medium", Typeface.NORMAL)
    color = this@GoatContextChip.color
  }
  private val em = fontSize
  private val botAvatar = content.botAvatar
  private val iconSide = if (botAvatar != null) em * 1.15f else em

  private val detailPaint = TextPaint(Paint.ANTI_ALIAS_FLAG).apply {
    textSize = fontSize * 0.84f
    typeface = Typeface.create("sans-serif-medium", Typeface.NORMAL)
    color = this@GoatContextChip.color
  }
  private val detailText = if (content.detail.isEmpty()) "" else " ${content.detail}"
  private val detailWidth = if (detailText.isEmpty()) 0f else detailPaint.measureText(detailText)

  val iconUri = content.iconUri
  private val iconPaint = Paint(Paint.ANTI_ALIAS_FLAG or Paint.FILTER_BITMAP_FLAG).apply {
    if (content.tintsIcon) {
      colorFilter =
        PorterDuffColorFilter(this@GoatContextChip.color, PorterDuff.Mode.SRC_IN)
    }
  }
  private val padding = density * 5
  private val hasIcon = iconUri.isNotEmpty() || botAvatar != null
  private val iconSlot = if (!hasIcon) 0f else iconSide + em * 0.25f
  val width = ceil(
    min(
      maximumWidth.coerceAtLeast(em * 3),
      paint.measureText(content.label) + detailWidth + iconSlot + padding * 2
    )
  )
  val height = ceil(max(paint.fontMetrics.descent - paint.fontMetrics.ascent, iconSide))
  private val text = TextUtils.ellipsize(
    content.label,
    paint,
    (width - iconSlot - padding * 2 - detailWidth).coerceAtLeast(0f),
    TextUtils.TruncateAt.MIDDLE
  ).toString()

  fun draw(canvas: Canvas, x: Float, y: Float) {
    canvas.save()
    canvas.translate(x, y)
    val iconTop = (height - iconSide) / 2
    val iconRect = RectF(padding, iconTop, padding + iconSide, iconTop + iconSide)
    val cachedBitmap = if (iconUri.isNotEmpty()) GoatChipIcons.cached(iconUri) else null
    if (botAvatar != null) {
      if (cachedBitmap != null) {
        drawCroppedBitmap(canvas, cachedBitmap, iconRect, botAvatar.crop)
      } else {
        drawBotAvatar(canvas, botAvatar, iconRect)
      }
    } else if (cachedBitmap != null) {
      canvas.drawBitmap(cachedBitmap, null, iconRect, iconPaint)
    }
    val baseline = -paint.fontMetrics.ascent + (height - (paint.fontMetrics.descent - paint.fontMetrics.ascent)) / 2
    canvas.drawText(text, padding + iconSlot, baseline, paint)
    if (detailText.isNotEmpty()) {
      canvas.drawText(
        detailText,
        padding + iconSlot + paint.measureText(text),
        baseline,
        detailPaint
      )
    }
    canvas.restore()
  }

  private fun drawCroppedBitmap(
    canvas: Canvas,
    bitmap: android.graphics.Bitmap,
    rect: RectF,
    crop: String
  ) {
    val side = rect.width()
    val radius = when (crop) {
      "square" -> max(2f, round(side * 0.08f))
      "rounded" -> max(4f, round(side * 0.24f))
      else -> side / 2f
    }
    val clipPath = Path().apply { addRoundRect(rect, radius, radius, Path.Direction.CW) }
    val bw = bitmap.width
    val bh = bitmap.height
    val srcRect = if (bw > 0 && bh > 0 && bw != bh) {
      val square = min(bw, bh)
      val left = (bw - square) / 2
      val top = (bh - square) / 2
      android.graphics.Rect(left, top, left + square, top + square)
    } else {
      null
    }
    canvas.save()
    canvas.clipPath(clipPath)
    canvas.drawBitmap(bitmap, srcRect, rect, iconPaint)
    canvas.restore()
  }

  private fun drawBotAvatar(canvas: Canvas, avatar: BotAvatar, rect: RectF) {
    val side = rect.width()
    if (avatar.glyph.isNotEmpty() && avatar.bodyPaths.isEmpty()) {
      val badgePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = color(avatar.badgeFill, Color.GRAY)
      }
      canvas.drawOval(rect, badgePaint)
      val glyphPaint = TextPaint(Paint.ANTI_ALIAS_FLAG).apply {
        textSize = side * 0.56f
        typeface = Typeface.create("sans-serif-medium", Typeface.BOLD)
        color = color(avatar.badgeTextFill, this@GoatContextChip.color)
        textAlign = Paint.Align.CENTER
      }
      val fm = glyphPaint.fontMetrics
      val centerY = rect.centerY() - (fm.ascent + fm.descent) / 2f
      canvas.drawText(avatar.glyph, rect.centerX(), centerY, glyphPaint)
      return
    }

    val minX = avatar.viewBox.getOrElse(0) { 0f }
    val minY = avatar.viewBox.getOrElse(1) { 0f }
    val vbW = avatar.viewBox.getOrElse(2) { 40f }.let { if (it > 0f) it else 40f }
    val vbH = avatar.viewBox.getOrElse(3) { 40f }.let { if (it > 0f) it else 40f }
    val scale = min(side / vbW, side / vbH)

    canvas.save()
    canvas.translate(
      rect.left + (side - vbW * scale) / 2f - minX * scale,
      rect.top + (side - vbH * scale) / 2f - minY * scale
    )
    canvas.scale(scale, scale)

    val bodyPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
      style = Paint.Style.FILL
      color = color(avatar.bodyFill, this@GoatContextChip.color)
    }
    for (ellipse in avatar.bodyEllipses) {
      canvas.drawOval(
        RectF(
          ellipse.cx - ellipse.rx,
          ellipse.cy - ellipse.ry,
          ellipse.cx + ellipse.rx,
          ellipse.cy + ellipse.ry
        ),
        bodyPaint
      )
    }
    for (pathStr in avatar.bodyPaths) {
      canvas.drawPath(parseVectorPath(pathStr), bodyPaint)
    }

    val eyePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
      style = Paint.Style.FILL
      color = color(avatar.eyesFill, Color.BLACK)
    }
    for (eye in avatar.eyes) {
      canvas.save()
      canvas.translate(eye.cx, eye.cy)
      if (eye.rotateDeg != 0f) {
        canvas.rotate(eye.rotateDeg)
      }
      val r = min(eye.rx, eye.ry)
      canvas.drawRoundRect(RectF(-eye.rx, -eye.ry, eye.rx, eye.ry), r, r, eyePaint)
      canvas.restore()
    }
    canvas.restore()
  }

  companion object {
    private val TOKEN_REGEX = Regex("[MLCZmlcz]|[-+]?(?:\\d+\\.?\\d*|\\.\\d+)(?:[eE][-+]?\\d+)?")

    private fun parseVectorPath(source: String): Path {
      val path = Path()
      val tokens = TOKEN_REGEX.findAll(source).map { it.value }.toList()
      var i = 0
      var cmd: Char? = null
      var curX = 0f
      var curY = 0f
      var startX = 0f
      var startY = 0f

      fun nextFloat(): Float? = tokens.getOrNull(i++)?.toFloatOrNull()

      while (i < tokens.size) {
        val tok = tokens[i]
        if (tok.length == 1 && tok[0].isLetter()) {
          cmd = tok[0]
          i += 1
        }
        when (cmd) {
          'M', 'm' -> {
            val x = nextFloat() ?: break
            val y = nextFloat() ?: break
            curX = if (cmd == 'm') curX + x else x
            curY = if (cmd == 'm') curY + y else y
            path.moveTo(curX, curY)
            startX = curX
            startY = curY
            cmd = if (cmd == 'm') 'l' else 'L'
          }
          'L', 'l' -> {
            val x = nextFloat() ?: break
            val y = nextFloat() ?: break
            curX = if (cmd == 'l') curX + x else x
            curY = if (cmd == 'l') curY + y else y
            path.lineTo(curX, curY)
          }
          'C', 'c' -> {
            val x1 = nextFloat() ?: break
            val y1 = nextFloat() ?: break
            val x2 = nextFloat() ?: break
            val y2 = nextFloat() ?: break
            val x = nextFloat() ?: break
            val y = nextFloat() ?: break
            val ox = if (cmd == 'c') curX else 0f
            val oy = if (cmd == 'c') curY else 0f
            path.cubicTo(ox + x1, oy + y1, ox + x2, oy + y2, ox + x, oy + y)
            curX = ox + x
            curY = oy + y
          }
          'Z', 'z' -> {
            path.close()
            curX = startX
            curY = startY
            cmd = null
          }
          else -> break
        }
      }
      return path
    }

    fun color(
      value: String,
      fallback: Int
    ): Int = runCatching {
      if (value.isEmpty()) return fallback
      // React Native hex colors put alpha last; Android's parser puts it first.
      val androidColor = if (value.length == 9 && value.startsWith("#")) {
        "#${value.takeLast(2)}${value.substring(1, 7)}"
      } else {
        value
      }
      Color.parseColor(androidColor)
    }.getOrDefault(fallback)
  }
}
