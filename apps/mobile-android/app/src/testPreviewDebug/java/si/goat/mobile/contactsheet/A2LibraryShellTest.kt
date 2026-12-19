package si.goat.mobile.contactsheet

import android.content.Intent
import android.content.Context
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
import org.robolectric.annotation.Implementation
import org.robolectric.annotation.Implements
import si.goat.mobile.DemoLaunch
import si.goat.mobile.MainActivity
import si.goat.mobile.core.AppThemeMode
import si.goat.mobile.cutover.AndroidEncryptedSecretStore

/** Keystore is absent in Robolectric; this substitute exists only in the headless test JVM. */
@Implements(AndroidEncryptedSecretStore.Companion::class)
class ShadowArtifactSecretStore {
    @Implementation
    fun open(context: Context): AndroidEncryptedSecretStore {
        val constructor = AndroidEncryptedSecretStore::class.java.getDeclaredConstructor(android.content.SharedPreferences::class.java)
        constructor.isAccessible = true
        return constructor.newInstance(context.getSharedPreferences("test-artifact-cache", Context.MODE_PRIVATE))
    }
}

/** RN features/workspace/LibraryTabScreen.tsx:325-697, rendered in the demo shell. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi", shadows = [ShadowArtifactSecretStore::class])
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
                    ui.click("people")
                    ui.assertShows("All memory · people")
                    shot("folder")
                    ui.click("Alice, people/alice.md")
                    ui.assertShows("people/alice.md")
                    shot("reader")
                    activity.onBackPressedDispatcher.onBackPressed(); ui.settle()
                    activity.onBackPressedDispatcher.onBackPressed(); ui.settle()
                    ui.click("Files"); ui.assertShows("goat2"); ui.assertShows("Search GOAT Bot's files"); shot("files")
                    ui.click("Artifacts"); ui.assertShows("Release report"); shot("artifacts")
                    ui.click("Open Release report"); ui.assertShows("Release report"); shot("viewer")
                    activity.onBackPressedDispatcher.onBackPressed(); ui.settle()
                    ui.click("Filter library"); ui.assertShows("Filter artifacts by title"); shot("filter")
                    ui.type("Search artifacts", "not found"); ui.assertShows("No matching artifacts"); shot("artifacts-filtered-empty")
                } finally {
                    controller.pause().stop().destroy()
                }
            }
        }
    }

    @Test fun artifactRouteSurvivesActivityRecreation() {
        val intent = Intent(ApplicationProvider.getApplicationContext(), MainActivity::class.java)
            .putExtra(DemoLaunch.EXTRA_DEMO, true)
        val frames = DeterministicWindowRecomposer()
        frames.withFrames {
            val controller = Robolectric.buildActivity(MainActivity::class.java, intent)
            try {
                controller.setup()
                val ui = ComposeWindowDriver(frames.clock)
                ui.settle(); ui.click("Library"); ui.click("Artifacts"); ui.assertShows("Release report")
                ui.click("Open Release report"); ui.assertShows("Versions")
                controller.recreate(); ui.settle()
                ui.assertShows("Release report"); ui.assertShows("Versions")
            } finally {
                controller.pause().stop().destroy()
            }
        }
    }
}
