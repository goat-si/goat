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
import si.goat.mobile.app.MainActivity
import si.goat.mobile.core.auth.AppThemeMode

/** RN features/workspace/LibraryTabScreen.tsx:325-697, rendered in the demo shell. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class A2LibraryShellTest {
    @Test fun libraryWalkInBothThemes() {
        for (theme in listOf(AppThemeMode.LIGHT, AppThemeMode.DARK)) {
            val intent = Intent(ApplicationProvider.getApplicationContext(), MainActivity::class.java)
                .putExtra(DemoLaunch.EXTRA_DEMO, true)
            val frames = DeterministicWindowRecomposer()
            frames.withFrames {
                val controller = Robolectric.buildActivity(MainActivity::class.java, intent)
                try {
                    controller.setup()
                    val activity = controller.get()
                    runBlocking { activity.activeCoreClient.updateAppTheme(theme) }
                    val ui = ComposeWindowDriver(frames.clock)
                    ui.settle()
                    ui.click("Library")
                    ui.assertShows("4 memory files")
                    fun shot(name: String) {
                        val metrics = Resources.getSystem().displayMetrics
                        ui.writePng(ui.render(metrics.widthPixels, metrics.heightPixels),
                            File("build/outputs/a2-library/$name-${theme.name.lowercase()}.png"))
                    }
                    shot("memory")
                    ui.scrollVertically(2000f); ui.assertShows("Remember the project context."); shot("bot-notes"); ui.scrollVertically(-2000f)
                    ui.click("people")
                    ui.assertShows("All memory · people")
                    shot("folder")
                    ui.click("Alice, people/alice.md")
                    ui.assertShows("people/alice.md")
                    shot("reader")
                    activity.onBackPressedDispatcher.onBackPressed(); ui.settle()
                    activity.onBackPressedDispatcher.onBackPressed(); ui.settle()
                    ui.click("Files"); ui.assertShows("goat2"); ui.assertShows("Search GOAT Bot's files"); shot("files")
                    ui.click("Filter library"); ui.assertShows("Filter projects by name or path"); shot("filter")
                    ui.click("Filter library")
                    ui.click("Artifacts")
                    ui.assertShows("Release readiness report")
                    shot("artifacts")
                    ui.click("Open Release readiness report")
                    ui.assertShows("of 3")
                    shot("artifact-viewer")
                } finally {
                    controller.pause().stop().destroy()
                }
            }
        }
    }

}
