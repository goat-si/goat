package si.goat.mobile.features.bots.face

import android.graphics.Canvas
import android.graphics.Matrix
import android.graphics.Paint
import android.graphics.RadialGradient
import android.graphics.RectF
import android.graphics.Shader
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.toArgb

/** The rules of size for the drawing (docs/MOTION.md 1.2). */
internal const val FLAT_FACE_DP = 20f
internal const val HERO_FACE_DP = 56f

/** GOAT's own colours, the `--g3d-*` values of apps/web/src/face/botFace3d.css. Avatar art, not theme tokens. */
private class GoatInk(
    val flat: Int, val dome: IntArray, val eyes: Int, val near: Int, val sheen: Int, val ground: Int,
)

private val LIGHT = GoatInk(
    flat = 0xFF0B0C0E.toInt(), dome = intArrayOf(0xFF2B2D32.toInt(), 0xFF121316.toInt(), 0xFF08090B.toInt()),
    eyes = 0xFFFFFFFF.toInt(), near = 0xFF30333A.toInt(), sheen = white(.06f), ground = black(.14f),
)
private val DARK = GoatInk(
    flat = 0xFFF2F3F6.toInt(), dome = intArrayOf(0xFFFFFFFF.toInt(), 0xFFF1F2F5.toInt(), 0xFFD3D7E0.toInt()),
    eyes = 0xFF0E1014.toInt(), near = 0xFFC3C9D4.toInt(), sheen = white(.45f), ground = black(.48f),
)

private fun white(alpha: Float) = Color.White.copy(alpha = alpha).toArgb()
private fun black(alpha: Float) = Color.Black.copy(alpha = alpha).toArgb()

/** What a face is drawn as. Without [accent] GOAT has its own colours and a shape has [ink] with [paper] eyes. */
internal data class BotFaceLook(val rig: String, val accent: Color?, val ink: Color, val paper: Color, val isDark: Boolean)

/**
 * Draws a picture in the paint order of docs/design/2026-12-23-bot-face-3d-prd.md section 4.2. The paints are made once
 * for a look and a size. Nothing is allocated while drawing.
 */
internal class BotFacePaint(look: BotFaceLook, sizeDp: Float, /** The resting head in face units. */ val bounds: RectF) {
    private val isGoat = look.rig == BotFaceLibrary.GOAT_RIG
    private val goat = if (look.isDark) DARK else LIGHT
    private val hasOwnColours = isGoat && look.accent == null
    private val isFlat = sizeDp <= FLAT_FACE_DP
    private val hasShadow = sizeDp >= HERO_FACE_DP

    private val head = fill(if (hasOwnColours) goat.flat else (look.accent ?: look.ink).toArgb())
    private val eyes = fill(if (hasOwnColours) goat.eyes else if (look.accent != null) Color.White.toArgb() else look.paper.toArgb())
    private val near = fill(if (hasOwnColours) goat.near else white(.12f))
    private val nearAlpha = near.alpha

    /** Light and shade over a colour. GOAT's own colours have them in their gradient. */
    private val dome: Paint?
    private val sheen: Paint?
    private val ground: Paint?
    private val groundY = if (isGoat) 21.2f else 21f

    init {
        if (hasOwnColours && !isFlat) head.shader = oval(9.75f, 8.55f, 12.7f, 11.2f, goat.dome, DOME_STOPS)
        dome = if (hasOwnColours || isFlat) null else fill(Color.Black.toArgb()).apply {
            shader = inBounds(.38f, .30f, .68f, intArrayOf(white(if (isGoat) .18f else .2f), white(0f), black(.22f)), DOME_STOPS)
        }
        sheen = if (isFlat) null else fill(Color.Black.toArgb()).apply {
            val light = if (isGoat) goat.sheen else white(.1f)
            shader = inBounds(.62f, .86f, .54f, intArrayOf(light, white(0f)), null)
        }
        ground = if (!hasShadow) null else fill(Color.Black.toArgb()).apply {
            val shade = if (isGoat) goat.ground else LIGHT.ground
            shader = oval(CENTRE_X, groundY, if (isGoat) 6.2f else 6f, if (isGoat) 1.3f else 1.25f, intArrayOf(shade, black(0f)), null)
        }
    }

    /** The face box fills the square from 0 to [side]. A moving face may leave it. */
    fun draw(canvas: Canvas, picture: BotFacePicture, side: Float) {
        val outer = canvas.save()
        canvas.scale(side / BOX, side / BOX)
        canvas.translate(-BOX_START, -BOX_START)
        ground?.let { drawShadow(canvas, it, picture.lift) }
        canvas.concat(picture.transform)
        drawLayer(canvas, picture, BotFaceLayer.BACK, head)
        drawLayer(canvas, picture, BotFaceLayer.BODY, head)
        // The front covers this light and gets its own, so each point has it once and the eyes never do.
        dome?.let { canvas.drawPath(picture.head, it) }
        sheen?.let { canvas.drawPath(picture.head, it) }
        drawLayer(canvas, picture, BotFaceLayer.EYES, eyes)
        drawLayer(canvas, picture, BotFaceLayer.FRONT, head)
        if (!isFlat) drawLayer(canvas, picture, BotFaceLayer.NEAR, near, nearAlpha)
        val front = picture.layers[BotFaceLayer.FRONT.ordinal]
        dome?.let { canvas.drawPath(front, it) }
        sheen?.let { canvas.drawPath(front, it) }
        canvas.restoreToCount(outer)
    }

    private fun drawLayer(canvas: Canvas, picture: BotFacePicture, layer: BotFaceLayer, paint: Paint, alpha: Int = 255) {
        val opacity = picture.opacity[layer.ordinal]
        if (opacity <= 0f) return
        paint.alpha = (alpha * opacity).toInt().coerceIn(0, 255)
        canvas.drawPath(picture.layers[layer.ordinal], paint)
    }

    /** It stays on the ground: smaller and lighter the higher the face is. */
    private fun drawShadow(canvas: Canvas, paint: Paint, lift: Float) {
        val height = (lift / HIGHEST_LIFT).coerceIn(0f, 1f)
        val scale = 1f - .5f * height
        paint.alpha = (255 * (1f - .7f * height)).toInt()
        val saved = canvas.save()
        canvas.scale(scale, scale, CENTRE_X, groundY)
        canvas.drawOval(CENTRE_X - 6.2f, groundY - 1.3f, CENTRE_X + 6.2f, groundY + 1.3f, paint)
        canvas.restoreToCount(saved)
    }

    private fun fill(argb: Int) = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = argb }

    private fun inBounds(x: Float, y: Float, radius: Float, colors: IntArray, stops: FloatArray?) = oval(
        bounds.left + x * bounds.width(), bounds.top + y * bounds.height(), radius * bounds.width(), radius * bounds.height(), colors, stops,
    )

    private fun oval(x: Float, y: Float, radiusX: Float, radiusY: Float, colors: IntArray, stops: FloatArray?): Shader =
        RadialGradient(0f, 0f, 1f, colors, stops, Shader.TileMode.CLAMP).apply {
            setLocalMatrix(Matrix().apply { setScale(radiusX, radiusY); postTranslate(x, y) })
        }

    companion object {
        /** The face box is "2 2 20 20". */
        const val BOX = 20f
        const val BOX_START = 2f
        private const val CENTRE_X = 12f
        private const val HIGHEST_LIFT = 8f
        private val DOME_STOPS = floatArrayOf(0f, .48f, 1f)
    }
}
