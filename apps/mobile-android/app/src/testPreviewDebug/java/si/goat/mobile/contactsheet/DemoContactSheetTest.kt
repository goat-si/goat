package si.goat.mobile.contactsheet

import android.content.Intent
import android.content.res.Resources
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.Rect
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.shadows.ShadowChoreographer
import si.goat.mobile.DemoLaunch
import si.goat.mobile.MainActivity
import si.goat.mobile.core.AppThemeMode
import java.io.File
import java.time.Duration

/**
 * Headless contact sheet of every screen reachable on the trunk, Light and Dark, on the debug demo
 * launch (preview fixtures). Each step clicks the same control a user would, so a screen that
 * renders here is reachable from the app shell. Images land in build/outputs/contact-sheet/.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class DemoContactSheetTest {

    private val outputDir = File("build/outputs/contact-sheet")

    // An open Material DropdownMenu (the composer + menu) polls its position every frame. With Robolectric's
    // default unpaused Choreographer each frame schedules the next one at once, so looper.idle() never returns
    // until the heap runs out and the window recomposer dies. Paused, frames advance only in settle()'s idleFor.
    @Before
    fun pauseChoreographer() {
        ShadowChoreographer.setPaused(true)
        ShadowChoreographer.setFrameDelay(Duration.ofMillis(16))
    }

    @After
    fun resetChoreographer() {
        ShadowChoreographer.reset()
    }

    @Test
    fun everyReachableDemoScreenRendersInLightAndDark() {
        outputDir.deleteRecursively()
        val shots = mutableListOf<Pair<String, File>>()
        for (theme in listOf(AppThemeMode.LIGHT, AppThemeMode.DARK)) {
            shots += captureWalk(theme)
        }
        assertTrue(shots.all { it.second.length() > 0 })
        // Whole walk at a third of full size, then one sheet per theme at half size for reading.
        writeSheet(shots, File(outputDir, "android-trunk-contact-sheet.png"), divisor = 3)
        for (theme in listOf("light", "dark")) {
            val themed = shots.filter { it.first.endsWith("-$theme") }
            writeSheet(themed, File(outputDir, "android-trunk-contact-sheet-$theme.png"), divisor = 2)
        }
    }

    private fun captureWalk(theme: AppThemeMode): List<Pair<String, File>> {
        val intent = Intent(ApplicationProvider.getApplicationContext(), MainActivity::class.java)
            .putExtra(DemoLaunch.EXTRA_DEMO, true)
        val controller = Robolectric.buildActivity(MainActivity::class.java, intent).setup()
        val activity = controller.get()
        runBlocking { activity.activeCoreClient.updateAppTheme(theme) }
        val ui = ComposeWindowDriver()
        ui.settle()
        // Robolectric windows are not in touch mode, so Compose gives the first text field initial
        // keyboard focus. A phone does not, so drop it before the first capture.
        activity.window.decorView.findFocus()?.clearFocus()
        ui.settle()
        val suffix = theme.name.lowercase()
        val metrics = Resources.getSystem().displayMetrics
        val shots = mutableListOf<Pair<String, File>>()
        fun shot(name: String) {
            val file = File(outputDir, "$name-$suffix.png")
            ui.writePng(ui.render(metrics.widthPixels, metrics.heightPixels), file)
            shots += "$name-$suffix" to file
        }
        fun back() {
            activity.onBackPressedDispatcher.onBackPressed()
            ui.settle()
        }

        WALK.forEachIndexed { index, step ->
            try {
                step(ui, ::shot, ::back)
            } catch (failure: AssertionError) {
                // Keep what the screen showed when the step failed, for diagnosis.
                val file = File(outputDir, "FAILED-step${index + 1}-$suffix.png")
                ui.writePng(ui.render(metrics.widthPixels, metrics.heightPixels), file)
                throw AssertionError("Walk step ${index + 1} ($suffix) failed: ${failure.message}", failure)
            }
        }
        controller.pause().stop().destroy()
        return shots
    }

    /** Two rows of thumbnails at 1/[divisor] size: with both themes, Light on top and Dark below. */
    private fun writeSheet(shots: List<Pair<String, File>>, file: File, divisor: Int) {
        val ordered = shots.sortedWith(compareBy({ it.first.endsWith("-dark") }, { it.first }))
        val thumbs = ordered.map { (name, png) ->
            name to android.graphics.BitmapFactory.decodeFile(png.absolutePath)
        }
        val columns = (thumbs.size + 1) / 2
        val thumbWidth = thumbs.first().second.width / divisor
        val thumbHeight = thumbs.first().second.height / divisor
        val label = 14 * 6 / divisor
        val sheet = Bitmap.createBitmap(columns * thumbWidth, 2 * (thumbHeight + label), Bitmap.Config.ARGB_8888)
        val canvas = Canvas(sheet)
        canvas.drawColor(Color.rgb(40, 40, 40))
        val paint = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = Color.WHITE; textSize = label * 0.65f }
        thumbs.forEachIndexed { index, (name, bitmap) ->
            val left = (index % columns) * thumbWidth
            val top = (index / columns) * (thumbHeight + label)
            canvas.drawText(name, left + 6f, top + label * 0.72f, paint)
            canvas.drawBitmap(bitmap, null, Rect(left, top + label, left + thumbWidth, top + label + thumbHeight), null)
        }
        ComposeWindowDriver().writePng(sheet, file)
    }
}
