package ai.trygoat.bridge.access

import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import ai.trygoat.bridge.rpc.CapturedImage
import java.io.ByteArrayOutputStream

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

