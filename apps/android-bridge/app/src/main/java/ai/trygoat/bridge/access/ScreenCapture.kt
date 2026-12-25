package ai.trygoat.bridge.access

import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import ai.trygoat.bridge.rpc.BridgeException
import ai.trygoat.bridge.rpc.CapturedImage
import ai.trygoat.bridge.rpc.ErrorCode
import java.io.ByteArrayOutputStream

/** Puts the windows of a screen into one picture of the size of the display. What is not an app or the keyboard stays black. */
object WindowPicture {
    suspend fun compose(read: ScreenRead, pictureOf: suspend (Int) -> Bitmap?): CapturedImage {
        val display = Bitmap.createBitmap(read.size.width, read.size.height, Bitmap.Config.ARGB_8888)
        val canvas = Canvas(display).apply { drawColor(Color.BLACK) }
        try {
            for (window in read.windows.asReversed()) {
                if (window.kind != WindowKind.APPLICATION && window.kind != WindowKind.INPUT_METHOD) continue
                if (window.bounds.isEmpty) continue
                val picture = pictureOf(window.id)
                // The areas to hide are known in places of the display. A picture with a shadow or another scale would move the text
                // away from them, so it counts as no picture.
                val fitting = picture?.takeIf { it.width == window.bounds.width && it.height == window.bounds.height }
                if (fitting != null) {
                    canvas.drawBitmap(fitting, window.bounds.left.toFloat(), window.bounds.top.toFloat(), null)
                } else if (window.kind == WindowKind.INPUT_METHOD) {
                    // Keyboards for passwords protect themselves. Without them the picture is still of use.
                    val paint = Paint().apply { color = Color.BLACK }
                    with(window.bounds) { canvas.drawRect(left.toFloat(), top.toFloat(), right.toFloat(), bottom.toFloat(), paint) }
                }
                picture?.recycle()
                if (fitting == null && window.kind == WindowKind.APPLICATION) {
                    throw BridgeException(ErrorCode.SCREENSHOT_FAILED, "Android gave no fitting picture of an app.")
                }
            }
        } catch (error: Throwable) {
            display.recycle()
            throw error
        }
        return BitmapImage(display)
    }
}

/** A picture of the display in memory. It is never written to a file. */
class BitmapImage(private val bitmap: Bitmap) : CapturedImage {
    override val width: Int get() = bitmap.width
    override val height: Int get() = bitmap.height

    override fun isBlank(): Boolean {
        // The bars at the top and bottom keep their content above a protected app, so only the middle counts.
        val top = height / 10
        val bottom = height - height / 10
        for (row in 0 until SAMPLES) {
            val y = top + (bottom - top) * row / SAMPLES
            for (column in 0 until SAMPLES) {
                if (bitmap.getPixel(width * column / SAMPLES, y) != Color.BLACK) return false
            }
        }
        return true
    }

    override fun toJpeg(hiddenAreas: List<Bounds>, maxBytes: Int): ByteArray? {
        val canvas = Canvas(bitmap)
        val paint = Paint().apply { color = Color.BLACK }
        for (area in hiddenAreas) {
            canvas.drawRect(area.left.toFloat(), area.top.toFloat(), area.right.toFloat(), area.bottom.toFloat(), paint)
        }
        for (quality in QUALITIES) {
            val out = ByteArrayOutputStream()
            if (bitmap.compress(Bitmap.CompressFormat.JPEG, quality, out) && out.size() <= maxBytes) return out.toByteArray()
        }
        return null
    }

    override fun close() = bitmap.recycle()

    private companion object {
        const val SAMPLES = 24
        val QUALITIES = listOf(85, 70, 50, 30)
    }
}

