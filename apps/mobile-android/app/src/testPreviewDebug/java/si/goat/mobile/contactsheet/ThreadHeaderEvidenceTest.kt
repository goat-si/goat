package si.goat.mobile.contactsheet

import android.content.Intent
import android.content.res.Resources
import android.view.View
import androidx.test.core.app.ApplicationProvider
import java.io.File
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
import org.robolectric.shadows.ShadowTrace
import si.goat.mobile.DemoLaunch
import si.goat.mobile.app.MainActivity
import si.goat.mobile.core.auth.AppThemeMode

/**
 * Headless Light and Dark PNG evidence for [si.goat.mobile.features.threads.detail.ThreadHeaderBar]
 * launched through the real app shell ([MainActivity] with preview demo fixtures):
 * - `header-plain-{light,dark}.png`: plain thread header
 * - `header-menu-open-{light,dark}.png`: header with the "Thread actions" menu panel visible
 * - `header-find-open-{light,dark}.png`: header with `ConversationFindBar` open
 *
 * Output lands in `build/outputs/header-evidence/`.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class ThreadHeaderEvidenceTest {

    private val outputDir = File("build/outputs/header-evidence")

    @Before
    fun configureChoreographer() {
        // Compose Popup polls withInfiniteAnimationFrameNanos via Choreographer.postFrameCallback;
        // a 16ms post-frame delay stops PausedLooper.idleFor from spinning infinitely in Robolectric.
        @Suppress("DEPRECATION")
        ShadowChoreographer.setPostFrameCallbackDelay(16)
        ShadowTrace.setEnabled(false)
    }

    @After
    fun tearDown() {
        clearWindows()
        ShadowChoreographer.reset()
        ShadowTrace.reset()
    }

    private fun clearWindows() {
        val globalClass = Class.forName("android.view.WindowManagerGlobal")
        val global = globalClass.getMethod("getInstance").invoke(null)
        val remove = globalClass.getMethod("removeView", View::class.java, Boolean::class.javaPrimitiveType)
        ComposeWindowDriver().rootViews().forEach { view -> runCatching { remove.invoke(global, view, true) } }
    }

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

        ui.click("Threads")
        ui.click("M3-B Android 4-screen interactive MVP")
        ui.assertShows("Thread actions")
        ui.assertShows("goat · Mac Studio (Office)")
        shot("header-plain")

        // Drive the real anchored DropdownMenu popup through the app shell.
        ui.click("Thread actions")
        ui.assertShows("Copy thread")
        ui.assertShows("Find in thread")
        ui.settle(3_000)
        shot("header-menu-open")
        ui.click("Find in thread")
        ui.assertShows("Close find")
        shot("header-find-open")

        controller.pause().stop().destroy()
        clearWindows()
        return captured
    }
}
