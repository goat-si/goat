package si.goat.mobile.contactsheet

import android.content.Intent
import android.content.res.Resources
import androidx.test.core.app.ApplicationProvider
import java.io.File
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.DemoLaunch
import si.goat.mobile.MainActivity
import si.goat.mobile.core.AppThemeMode

/**
 * Headless Light and Dark PNG evidence for [si.goat.mobile.ui.features.thread.ThreadHeaderBar]
 * launched through the real app shell ([MainActivity] with preview demo fixtures):
 * - header plain
 * - with the "Thread actions" anchored overflow menu open
 * - with the ConversationFindBar open
 *
 * Output lands in `build/outputs/header-evidence/`.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class ThreadHeaderEvidenceTest {

    private val outputDir = File("build/outputs/header-evidence")

    @Test
    fun capturesThreadHeaderStatesInLightAndDark() {
        outputDir.deleteRecursively()
        val files = mutableListOf<File>()
        for (theme in listOf(AppThemeMode.LIGHT, AppThemeMode.DARK)) {
            files += captureTheme(theme)
        }
        assertTrue(
            "Expected 6 non-empty PNGs, got ${files.map { "${it.name}=${it.length()}" }}",
            files.size == 6 && files.all { it.exists() && it.length() > 0 },
        )
    }

    private fun captureTheme(theme: AppThemeMode): List<File> {
        val intent = Intent(ApplicationProvider.getApplicationContext(), MainActivity::class.java)
            .putExtra(DemoLaunch.EXTRA_DEMO, true)
        val controller = Robolectric.buildActivity(MainActivity::class.java, intent).setup()
        val activity = controller.get()
        runBlocking { activity.activeCoreClient.updateAppTheme(theme) }
        val ui = ComposeWindowDriver()
        ui.settle()
        activity.window.decorView.findFocus()?.clearFocus()
        ui.settle()

        val suffix = theme.name.lowercase()
        val metrics = Resources.getSystem().displayMetrics
        val captured = mutableListOf<File>()
        fun shot(name: String) {
            val file = File(outputDir, "$name-$suffix.png")
            ui.writePng(ui.render(metrics.widthPixels, metrics.heightPixels), file)
            captured += file
        }

        ui.click("M3-B Android 4-screen interactive MVP")
        ui.assertShows("Thread actions")
        ui.assertShows("goat · Mac Studio (Office)")
        shot("header-plain")

        ui.click("Thread actions")
        ui.assertShows("Copy thread")
        ui.assertShows("Find in thread")
        shot("header-menu-open")

        ui.click("Find in thread")
        ui.assertShows("Close find")
        shot("header-find-open")

        controller.pause().stop().destroy()
        return captured
    }
}
