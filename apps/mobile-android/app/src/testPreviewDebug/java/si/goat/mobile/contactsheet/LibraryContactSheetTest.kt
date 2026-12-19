package si.goat.mobile.contactsheet

import android.content.Intent
import android.content.res.Resources
import androidx.test.core.app.ApplicationProvider
import java.io.File
import kotlinx.coroutines.runBlocking
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.DemoLaunch
import si.goat.mobile.MainActivity
import si.goat.mobile.core.AppThemeMode

/** RN features/workspace/LibraryTabScreen.tsx:325-448,547-627. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class LibraryContactSheetTest {
    @Test
    fun libraryStatesRenderInBothThemes() {
        for (theme in listOf(AppThemeMode.LIGHT, AppThemeMode.DARK)) {
            for (demo in listOf(true, false)) {
                val intent = Intent(ApplicationProvider.getApplicationContext(), MainActivity::class.java)
                    .putExtra(DemoLaunch.EXTRA_DEMO, demo)
                val controller = Robolectric.buildActivity(MainActivity::class.java, intent).setup()
                val activity = controller.get()
                runBlocking { activity.activeCoreClient.updateAppTheme(theme) }
                val ui = ComposeWindowDriver()
                ui.settle()
                activity.window.decorView.findFocus()?.clearFocus()
                ui.settle()
                ui.click("Library")
                val metrics = Resources.getSystem().displayMetrics
                fun capture(name: String) {
                    ui.writePng(ui.render(metrics.widthPixels, metrics.heightPixels),
                        File("build/outputs/library/$name-${theme.name.lowercase()}.png"))
                }
                if (demo) {
                    ui.assertShows("Memory")
                    capture("memory")
                    ui.click("Files")
                    ui.assertShows("goat2")
                    capture("files")
                    ui.click("Filter library")
                    ui.assertShows("Filter projects by name or path")
                    capture("filter")
                } else {
                    ui.click("Files")
                    ui.assertShows("Pair a machine to browse files")
                    capture("pair")
                }
                controller.pause().stop().destroy()
            }
        }
    }
}
