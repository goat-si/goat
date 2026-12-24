package si.goat.mobile.features.bots.face

import android.graphics.Matrix
import android.graphics.Path
import android.graphics.RectF
import java.nio.ByteBuffer
import java.nio.ByteOrder

/** The outlines of one picture, ready to draw. A moving face loads every new picture into the same paths. */
internal class BotFacePicture {
    val layers: Array<Path> = Array(BotFaceLayer.entries.size) { Path() }
    val opacity = FloatArray(BotFaceLayer.entries.size)

    /** Back and body as one outline. */
    val head = Path()
    val transform = Matrix()
    var lift = 0f
        private set

    private val matrix = FloatArray(9).also { it[Matrix.MPERSP_2] = 1f }
    private var points = FloatArray(0)
    private var ends = ShortArray(0)

    fun load(frame: BotFaceFrame) {
        val floats = ByteBuffer.wrap(frame.points).order(ByteOrder.LITTLE_ENDIAN).asFloatBuffer()
        val shorts = ByteBuffer.wrap(frame.ends).order(ByteOrder.LITTLE_ENDIAN).asShortBuffer()
        if (points.size < floats.remaining()) points = FloatArray(floats.remaining())
        if (ends.size < shorts.remaining()) ends = ShortArray(shorts.remaining())
        floats.get(points, 0, floats.remaining())
        shorts.get(ends, 0, shorts.remaining())
        head.rewind()
        for (layer in BotFaceLayer.entries) {
            val i = layer.ordinal
            val path = layers[i]
            path.rewind()
            for (contour in frame.firstContour[i] until frame.firstContour[i] + frame.contours[i]) {
                path.addContour(contour)
                if (layer == BotFaceLayer.BACK || layer == BotFaceLayer.BODY) head.addContour(contour)
            }
            opacity[i] = frame.opacity[i]
        }
        matrix[Matrix.MSCALE_X] = frame.a
        matrix[Matrix.MSKEW_Y] = frame.b
        matrix[Matrix.MSKEW_X] = frame.c
        matrix[Matrix.MSCALE_Y] = frame.d
        matrix[Matrix.MTRANS_X] = frame.tx
        matrix[Matrix.MTRANS_Y] = frame.ty
        transform.setValues(matrix)
        lift = frame.lift
    }

    /** Where the head is, with its horns and ears, in face units. */
    fun bounds(): RectF {
        val bounds = RectF()
        val part = RectF()
        for (layer in OUTLINE) {
            layers[layer.ordinal].computeBounds(part, true)
            bounds.union(part)
        }
        transform.mapRect(bounds)
        return bounds
    }

    // The paths keep their default nonzero fill, so contours that overlap join without a gap.
    private fun Path.addContour(index: Int) {
        val start = if (index == 0) 0 else ends[index - 1].toInt() and 0xffff
        val end = ends[index].toInt() and 0xffff
        if (end - start < 3) return
        moveTo(points[2 * start], points[2 * start + 1])
        for (i in start + 1 until end) lineTo(points[2 * i], points[2 * i + 1])
        close()
    }

    private companion object {
        val OUTLINE = listOf(BotFaceLayer.BACK, BotFaceLayer.BODY, BotFaceLayer.FRONT)
    }
}
