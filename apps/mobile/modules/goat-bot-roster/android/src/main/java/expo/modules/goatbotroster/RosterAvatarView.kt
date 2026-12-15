package expo.modules.goatbotroster

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapShader
import android.graphics.Canvas
import android.graphics.Matrix
import android.graphics.Paint
import android.graphics.Path
import android.graphics.RectF
import android.graphics.Shader
import android.graphics.Typeface
import android.view.View
import kotlin.math.abs
import kotlin.math.ceil
import kotlin.math.max
import kotlin.math.sqrt

/** Steps from the parser into an android.graphics.Path. */
fun List<RosterPathOp>.toAndroidPath(): Path {
  val path = Path()
  for (op in this) when (op) {
    is RosterPathOp.Move -> path.moveTo(op.x.toFloat(), op.y.toFloat())
    is RosterPathOp.Line -> path.lineTo(op.x.toFloat(), op.y.toFloat())
    is RosterPathOp.Cubic -> path.cubicTo(
      op.x1.toFloat(), op.y1.toFloat(), op.x2.toFloat(), op.y2.toFloat(), op.x.toFloat(), op.y.toFloat(),
    )
    is RosterPathOp.Quad -> path.quadTo(op.x1.toFloat(), op.y1.toFloat(), op.x.toFloat(), op.y.toFloat())
    RosterPathOp.Close -> path.close()
  }
  return path
}

/**
 * One bot's avatar, drawn as GoatBotFaceAvatar draws it: the frame (fill, 1 dp ring, hairline inset), then
 * a photo, a vector face or a picture; and the needs-you dot on the corner when the row asks for it.
 */
class RosterAvatarView(context: Context, private val loader: RosterImageLoader) : View(context) {
  var model: RosterAvatarModel? = null
    private set
  private var showsDot = false
  private var palette: RosterPalette? = null
  private var photo: Bitmap? = null
  /** The photo that failed to load for this model; the face is drawn instead, as on React Native. */
  var failedPhoto: String? = null
    private set
  private var loadingPhoto: String? = null
  private val density = resources.displayMetrics.density
  private val paint = Paint(Paint.ANTI_ALIAS_FLAG)
  private val rect = RectF()

  init {
    importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO
  }

  /** The photo the avatar shows now (null while it loads, when none is set or after it failed). */
  val shownPhoto: Bitmap? get() = if (model?.photo?.uri != null && model?.photo?.uri != failedPhoto) photo else null

  fun bind(next: RosterAvatarModel, dot: Boolean, palette: RosterPalette) {
    val photoChanged = next.photo?.uri != model?.photo?.uri
    model = next
    showsDot = dot
    this.palette = palette
    if (photoChanged) {
      failedPhoto = null
      photo = null
      loadPhoto()
    }
    invalidate()
  }

  private fun loadPhoto() {
    val model = model ?: return
    val uri = model.photo?.uri ?: return
    if (uri == failedPhoto) return
    val pixels = ceil((model.size - 2) * density).toInt()
    loader.cached(uri, pixels)?.let { photo = it; return }
    loadingPhoto = uri
    loader.load(uri, pixels) { bitmap ->
      if (this.model?.photo?.uri != uri || loadingPhoto != uri) return@load
      loadingPhoto = null
      if (bitmap != null) photo = bitmap else failedPhoto = uri
      invalidate()
    }
  }

  override fun onDraw(canvas: Canvas) {
    super.onDraw(canvas)
    val model = model ?: return
    val palette = palette ?: return
    val size = model.size.toFloat() * density
    val photoModel = model.photo?.takeIf { it.uri != failedPhoto }
    val frame = photoModel?.frame ?: model.frame
    val radius = frame.radius.toFloat() * density
    paint.reset()
    paint.isAntiAlias = true
    paint.style = Paint.Style.FILL
    paint.color = frame.fill ?: palette.groupedCard
    rect.set(0f, 0f, size, size)
    canvas.drawRoundRect(rect, radius, radius, paint)
    if (photoModel == null && frame.inset != null) {
      paint.color = frame.inset
      rect.set(density, density, size - density, size - density)
      canvas.drawOval(rect, paint)
    }
    val bitmap = photo
    if (photoModel != null) {
      if (bitmap != null) {
        val inner = size - 2 * density
        val corner = max(2f * density, radius - density)
        val shader = BitmapShader(bitmap, Shader.TileMode.CLAMP, Shader.TileMode.CLAMP)
        val scale = max(inner / bitmap.width, inner / bitmap.height)
        val matrix = Matrix().apply {
          setScale(scale, scale)
          postTranslate(density + (inner - bitmap.width * scale) / 2, density + (inner - bitmap.height * scale) / 2)
        }
        shader.setLocalMatrix(matrix)
        paint.shader = shader
        rect.set(density, density, size - density, size - density)
        canvas.drawRoundRect(rect, corner, corner, paint)
        paint.shader = null
      }
    } else {
      when (val content = model.content) {
        is RosterContentModel.Art -> drawArt(canvas, content.art, size)
        is RosterContentModel.Picture -> drawPicture(canvas, content, size)
      }
    }
    frame.ring?.let { ring ->
      paint.style = Paint.Style.STROKE
      paint.strokeWidth = density
      paint.color = ring
      rect.set(density / 2, density / 2, size - density / 2, size - density / 2)
      canvas.drawRoundRect(rect, radius - density / 2, radius - density / 2, paint)
    }
    if (showsDot) {
      val dot = (if (model.size >= 66) 12f else 10f) * density
      val cx = size - dot / 2 + 2 * density
      val cy = -2 * density + dot / 2
      paint.style = Paint.Style.FILL
      paint.color = palette.screen
      canvas.drawCircle(cx, cy, dot / 2, paint)
      paint.color = palette.attention
      canvas.drawCircle(cx, cy, dot / 2 - 2 * density, paint)
    }
  }

  private fun drawArt(canvas: Canvas, art: RosterArtModel, size: Float) {
    val side = size * art.scale.toFloat()
    val unit = side / art.viewBox[2].toFloat()
    val place = Matrix().apply {
      setTranslate(-art.viewBox[0].toFloat(), -art.viewBox[1].toFloat())
      postScale(unit, side / art.viewBox[3].toFloat())
      postTranslate((size - side) / 2, (size - side) / 2)
    }
    for (item in art.paths) {
      val path = item.ops.toAndroidPath()
      var strokeScale = unit
      val transform = item.transform
      if (transform != null) {
        val own = Matrix().apply {
          setValues(
            floatArrayOf(
              transform[0].toFloat(), transform[2].toFloat(), transform[4].toFloat(),
              transform[1].toFloat(), transform[3].toFloat(), transform[5].toFloat(),
              0f, 0f, 1f,
            ),
          )
        }
        path.transform(own)
        strokeScale *= sqrt(abs(transform[0] * transform[3] - transform[1] * transform[2])).toFloat()
      }
      path.transform(place)
      paint.reset()
      paint.isAntiAlias = true
      item.fill?.let {
        paint.style = Paint.Style.FILL
        paint.color = it
        canvas.drawPath(path, paint)
      }
      item.stroke?.let {
        paint.style = Paint.Style.STROKE
        paint.color = it
        paint.strokeWidth = item.strokeWidth.toFloat() * strokeScale
        if (item.round) {
          paint.strokeCap = Paint.Cap.ROUND
          paint.strokeJoin = Paint.Join.ROUND
        }
        canvas.drawPath(path, paint)
      }
    }
  }

  /** Never scales with text size (allowFontScaling false); shrinks to fit like adjustsFontSizeToFit. */
  private fun drawPicture(canvas: Canvas, picture: RosterContentModel.Picture, size: Float) {
    paint.reset()
    paint.isAntiAlias = true
    paint.typeface = Typeface.DEFAULT
    paint.textAlign = Paint.Align.CENTER
    paint.color = picture.color
    paint.alpha = (picture.opacity * 255).toInt().coerceIn(0, 255)
    var textSize = picture.fontSize.toFloat() * density
    paint.textSize = textSize
    val width = paint.measureText(picture.text)
    if (width > size && width > 0) {
      textSize *= size / width
      paint.textSize = textSize
    }
    val metrics = paint.fontMetrics
    val baseline = size / 2 - (metrics.ascent + metrics.descent) / 2
    canvas.drawText(picture.text, size / 2, baseline, paint)
  }

  override fun onAttachedToWindow() {
    super.onAttachedToWindow()
    if (photo == null) loadPhoto()
  }
}
