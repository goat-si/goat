package si.goat.mobile.features.wave11f.preview

import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.RectF
import android.graphics.Typeface
import java.io.ByteArrayOutputStream

/**
 * Deterministic process-local JPEG frame renderer for Wave 11F Preview mode.
 *
 * Uses [Bitmap] + [Canvas] + [Bitmap.CompressFormat.JPEG] on Android and Robolectric.
 * Only when running under plain JVM unit tests where android.jar throws "not mocked",
 * falls back to a valid minimal 1x1 JPEG byte stream so state/model tests run without Robolectric.
 */
internal object PreviewDemoFrames {
    const val BROWSER_WIDTH = 800
    const val BROWSER_HEIGHT = 500
    const val PHONE_WIDTH = 360
    const val PHONE_HEIGHT = 780

    fun renderBrowserPageJpeg(
        url: String,
        title: String,
        subtitle: String,
        footerNote: String,
    ): ByteArray = renderJpegOrJvmStub(BROWSER_WIDTH, BROWSER_HEIGHT) { canvas ->
        val paint = Paint(Paint.ANTI_ALIAS_FLAG)

        // Browser background (recessed light canvas)
        canvas.drawColor(Color.rgb(240, 240, 242))

        // Top chrome strip
        paint.color = Color.rgb(252, 252, 253)
        canvas.drawRect(0f, 0f, BROWSER_WIDTH.toFloat(), 58f, paint)
        paint.color = Color.rgb(218, 220, 224)
        canvas.drawRect(0f, 57f, BROWSER_WIDTH.toFloat(), 58f, paint)

        // Window dots
        val dotColors = intArrayOf(
            Color.rgb(235, 107, 94),
            Color.rgb(245, 189, 79),
            Color.rgb(97, 196, 84),
        )
        dotColors.forEachIndexed { idx, color ->
            paint.color = color
            canvas.drawCircle(24f + idx * 18f, 29f, 5.5f, paint)
        }

        // URL pill
        paint.color = Color.rgb(236, 238, 241)
        canvas.drawRoundRect(RectF(88f, 14f, 764f, 44f), 15f, 15f, paint)
        paint.color = Color.rgb(68, 72, 82)
        paint.textSize = 15f
        paint.typeface = Typeface.MONOSPACE
        canvas.drawText(url.take(64), 106f, 34f, paint)

        // Page card ("Example Domain" layout)
        paint.color = Color.WHITE
        canvas.drawRoundRect(RectF(96f, 102f, 704f, 430f), 16f, 16f, paint)
        paint.style = Paint.Style.STROKE
        paint.strokeWidth = 1.5f
        paint.color = Color.rgb(220, 223, 228)
        canvas.drawRoundRect(RectF(96f, 102f, 704f, 430f), 16f, 16f, paint)
        paint.style = Paint.Style.FILL

        // Heading
        paint.color = Color.rgb(24, 26, 30)
        paint.textSize = 32f
        paint.typeface = Typeface.create(Typeface.SANS_SERIF, Typeface.BOLD)
        canvas.drawText(title.take(36), 140f, 174f, paint)

        // Body copy
        paint.color = Color.rgb(66, 70, 78)
        paint.textSize = 18f
        paint.typeface = Typeface.SANS_SERIF
        canvas.drawText(subtitle.take(58), 140f, 226f, paint)
        canvas.drawText("Demo live view rendered locally for Android Preview mode.", 140f, 258f, paint)

        // Divider + footer
        paint.color = Color.rgb(232, 234, 238)
        canvas.drawRect(140f, 310f, 660f, 311.5f, paint)
        paint.color = Color.rgb(104, 110, 120)
        paint.textSize = 14f
        canvas.drawText(footerNote.take(64), 140f, 352f, paint)
    }

    fun renderDevicePhoneJpeg(
        deviceName: String,
        hostLabel: String,
        statusNote: String,
    ): ByteArray = renderJpegOrJvmStub(PHONE_WIDTH, PHONE_HEIGHT) { canvas ->
        val paint = Paint(Paint.ANTI_ALIAS_FLAG)

        // Phone wallpaper/screen background
        canvas.drawColor(Color.rgb(245, 245, 247))

        // Status bar
        paint.color = Color.rgb(24, 26, 30)
        paint.textSize = 15f
        paint.typeface = Typeface.create(Typeface.SANS_SERIF, Typeface.BOLD)
        canvas.drawText("16:40", 24f, 36f, paint)
        paint.typeface = Typeface.SANS_SERIF
        paint.textSize = 13f
        paint.color = Color.rgb(92, 96, 106)
        canvas.drawText("5G  100%", 270f, 36f, paint)

        // Header card
        paint.color = Color.WHITE
        canvas.drawRoundRect(RectF(20f, 66f, 340f, 206f), 20f, 20f, paint)
        paint.style = Paint.Style.STROKE
        paint.strokeWidth = 1.5f
        paint.color = Color.rgb(220, 223, 228)
        canvas.drawRoundRect(RectF(20f, 66f, 340f, 206f), 20f, 20f, paint)
        paint.style = Paint.Style.FILL

        paint.color = Color.rgb(24, 26, 30)
        paint.textSize = 24f
        paint.typeface = Typeface.create(Typeface.SANS_SERIF, Typeface.BOLD)
        canvas.drawText(deviceName.take(20), 40f, 118f, paint)

        paint.color = Color.rgb(92, 96, 106)
        paint.textSize = 15f
        paint.typeface = Typeface.SANS_SERIF
        canvas.drawText("Android 15 · $hostLabel", 40f, 150f, paint)
        canvas.drawText(statusNote.take(36), 40f, 182f, paint)

        // App preview cards
        for (i in 0..2) {
            val top = 232f + i * 116f
            paint.color = Color.WHITE
            canvas.drawRoundRect(RectF(20f, top, 340f, top + 96f), 16f, 16f, paint)
            paint.color = Color.rgb(232, 234, 238)
            canvas.drawRoundRect(RectF(38f, top + 20f, 92f, top + 74f), 12f, 12f, paint)
            paint.color = Color.rgb(42, 46, 54)
            canvas.drawRoundRect(RectF(110f, top + 26f, 286f, top + 40f), 6f, 6f, paint)
            paint.color = Color.rgb(168, 173, 182)
            canvas.drawRoundRect(RectF(110f, top + 54f, 232f, top + 64f), 5f, 5f, paint)
        }

        // Gesture pill
        paint.color = Color.rgb(42, 46, 54)
        canvas.drawRoundRect(RectF(124f, 754f, 236f, 760f), 3f, 3f, paint)
    }

    private inline fun renderJpegOrJvmStub(
        width: Int,
        height: Int,
        draw: (Canvas) -> Unit,
    ): ByteArray {
        val bitmap = try {
            Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888)
        } catch (error: RuntimeException) {
            if (isUnmockedAndroidStub(error)) return MINIMAL_VALID_JPEG.copyOf()
            throw error
        }
        return try {
            val canvas = Canvas(bitmap)
            draw(canvas)
            val out = ByteArrayOutputStream()
            val encoded = bitmap.compress(Bitmap.CompressFormat.JPEG, 85, out)
            val bytes = out.toByteArray()
            if (encoded && bytes.size >= 4) bytes else MINIMAL_VALID_JPEG.copyOf()
        } catch (error: RuntimeException) {
            if (isUnmockedAndroidStub(error)) MINIMAL_VALID_JPEG.copyOf() else throw error
        } finally {
            runCatching { bitmap.recycle() }
        }
    }

    private fun isUnmockedAndroidStub(error: RuntimeException): Boolean =
        error.message?.contains("not mocked", ignoreCase = true) == true

    // Minimal valid 1x1 baseline JPEG (SOI FF D8 ... EOI FF D9) for plain-JVM unit tests without Robolectric.
    private val MINIMAL_VALID_JPEG: ByteArray = byteArrayOf(
        0xFF.toByte(), 0xD8.toByte(), 0xFF.toByte(), 0xE0.toByte(), 0x00, 0x10,
        0x4A, 0x46, 0x49, 0x46, 0x00, 0x01, 0x01, 0x01, 0x00, 0x48,
        0x00, 0x48, 0x00, 0x00, 0xFF.toByte(), 0xDB.toByte(), 0x00, 0x43,
        0x00, 0x03, 0x02, 0x02, 0x03, 0x02, 0x02, 0x03, 0x03, 0x03,
        0x03, 0x04, 0x03, 0x03, 0x04, 0x05, 0x08, 0x05, 0x05, 0x04,
        0x04, 0x05, 0x0A, 0x07, 0x07, 0x06, 0x08, 0x0C, 0x0A, 0x0C,
        0x0C, 0x0B, 0x0A, 0x0B, 0x0B, 0x0D, 0x0E, 0x12, 0x10, 0x0D,
        0x0E, 0x11, 0x0E, 0x0B, 0x0B, 0x10, 0x16, 0x10, 0x11, 0x13,
        0x14, 0x15, 0x15, 0x15, 0x0C, 0x0F, 0x17, 0x18, 0x16, 0x14,
        0x18, 0x12, 0x14, 0x15, 0x14, 0xFF.toByte(), 0xC0.toByte(), 0x00, 0x0B,
        0x08, 0x00, 0x01, 0x00, 0x01, 0x01, 0x01, 0x11, 0x00, 0xFF.toByte(),
        0xC4.toByte(), 0x00, 0x14, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x09, 0xFF.toByte(), 0xC4.toByte(), 0x00, 0x14, 0x10, 0x01, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0xFF.toByte(), 0xDA.toByte(), 0x00, 0x08, 0x01,
        0x01, 0x00, 0x00, 0x3F, 0x00, 0xD2.toByte(), 0xCF.toByte(), 0x20,
        0xFF.toByte(), 0xD9.toByte(),
    )
}
