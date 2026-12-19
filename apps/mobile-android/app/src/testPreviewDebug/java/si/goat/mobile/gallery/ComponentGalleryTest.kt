package si.goat.mobile.gallery

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import java.io.File
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/**
 * Headless gallery of every shared look component (lane A4: Android follows the iOS trunk), Light
 * and Dark, with Robolectric native graphics like the demo contact sheet. One PNG per section and
 * theme lands in build/outputs/component-gallery/, plus one sheet per theme and a Light | Dark sheet
 * for PR evidence.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class ComponentGalleryTest {

    private val outputDir = File("build/outputs/component-gallery")

    @Test
    fun everySharedComponentRendersInLightAndDark() {
        outputDir.deleteRecursively()
        val themes = listOf("light" to false, "dark" to true)
        val shots = mutableMapOf<String, List<File>>()
        ComponentHost().use { host ->
            for ((theme, dark) in themes) {
                shots[theme] = gallerySections.map { section ->
                    host.show(darkTheme = dark) { section.content() }
                    val bitmap = host.renderContent()
                    assertTrue("${section.name}-$theme rendered nothing", bitmap.height > 40)
                    assertTrue("${section.name}-$theme is one flat colour", hasDetail(bitmap))
                    File(outputDir, "${section.name}-$theme.png").also { ComponentHost.writePng(bitmap, it) }
                }
            }
        }
        assertEquals(gallerySections.size * 2, shots.values.sumOf { it.size })
        val light = stack(shots.getValue("light"))
        val dark = stack(shots.getValue("dark"))
        ComponentHost.writePng(light, File(outputDir, "android-a4-gallery-light.png"))
        ComponentHost.writePng(dark, File(outputDir, "android-a4-gallery-dark.png"))
        ComponentHost.writePng(sideBySide(light, dark), File(outputDir, "android-a4-gallery.png"))
        // Light and Dark must differ below the first label band: the theme reached the components.
        assertTrue("Light and Dark first sections match", light.getPixel(4, LABEL_BAND + 4) != dark.getPixel(4, LABEL_BAND + 4))
    }

    private fun hasDetail(bitmap: Bitmap): Boolean {
        val first = bitmap.getPixel(0, 0)
        val step = maxOf(1, bitmap.height / 40)
        for (y in 0 until bitmap.height step step) {
            for (x in 0 until bitmap.width step 8) {
                if (bitmap.getPixel(x, y) != first) return true
            }
        }
        return false
    }

    /** Sections stacked top to bottom with a thin label band above each. */
    private fun stack(files: List<File>): Bitmap {
        val bitmaps = files.map { BitmapFactory.decodeFile(it.absolutePath) }
        val band = LABEL_BAND
        val width = bitmaps.maxOf { it.width }
        val height = bitmaps.sumOf { it.height + band }
        val sheet = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888)
        val canvas = Canvas(sheet)
        canvas.drawColor(Color.rgb(40, 40, 40))
        val paint = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = Color.WHITE; textSize = 22f }
        var top = 0
        files.zip(bitmaps).forEach { (file, bitmap) ->
            canvas.drawText(file.nameWithoutExtension, 12f, top + band * 0.7f, paint)
            canvas.drawBitmap(bitmap, 0f, (top + band).toFloat(), null)
            top += band + bitmap.height
        }
        return sheet
    }

    private fun sideBySide(left: Bitmap, right: Bitmap): Bitmap {
        val gap = 24
        val sheet = Bitmap.createBitmap(
            left.width + gap + right.width,
            maxOf(left.height, right.height),
            Bitmap.Config.ARGB_8888,
        )
        val canvas = Canvas(sheet)
        canvas.drawColor(Color.rgb(40, 40, 40))
        canvas.drawBitmap(left, 0f, 0f, null)
        canvas.drawBitmap(right, (left.width + gap).toFloat(), 0f, null)
        return sheet
    }

    private companion object {
        const val LABEL_BAND = 36
    }
}
