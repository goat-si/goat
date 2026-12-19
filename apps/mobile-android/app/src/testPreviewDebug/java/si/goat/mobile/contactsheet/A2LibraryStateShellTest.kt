package si.goat.mobile.contactsheet

import android.content.Intent
import android.content.res.Resources
import androidx.test.core.app.ApplicationProvider
import androidx.compose.runtime.CompositionLocalProvider
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.ui.workspace.LocalWorkspaceDestinationExtension
import java.io.File
import kotlinx.coroutines.flow.MutableStateFlow
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.DemoLaunch
import si.goat.mobile.MainActivity
import si.goat.mobile.core.*
import si.goat.mobile.ui.theme.GoatNativeTheme
import si.goat.mobile.ui.workspace.GoatWorkspaceApp

/** RN features/workspace/LibraryTabScreen.tsx:451-478, 580-624. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class A2LibraryStateShellTest {
    @Test fun deniedAndPairInShell() {
        for (dark in listOf(false, true)) {
            val intent = Intent(ApplicationProvider.getApplicationContext(), MainActivity::class.java).putExtra(DemoLaunch.EXTRA_DEMO, true)
            val controller = Robolectric.buildActivity(MainActivity::class.java, intent).setup()
            val preview = controller.get().activeCoreClient as PreviewGoatCoreClient
            val denied = object : GoatCoreClient by preview, GoatLibraryClient {
                override val libraryProjects = preview.libraryProjects
                override val libraryPhoneCapabilities = MutableStateFlow(mapOf("host-mac-lan" to LibraryPhoneCapabilities(supportsHostMemory = false)))
            }
            val host = DeterministicComposeHost(controller.get()) { GoatNativeTheme(darkTheme = dark) { GoatWorkspaceApp(denied) } }
            try {
                val ui = ComposeWindowDriver(host.clock); ui.settle(); ui.click("Library"); ui.assertShows("Memory is managed on")
                shot(ui, "denied", dark)
            } finally { host.dispose(); controller.pause().stop().destroy() }
            val pair = Robolectric.buildActivity(MainActivity::class.java, intent).setup()
            val pairHost = DeterministicComposeHost(pair.get()) { GoatNativeTheme(darkTheme = dark) {
                CompositionLocalProvider(LocalWorkspaceDestinationExtension provides { register(GoatRouteName.SettingsEnvironmentNew) { } }) {
                    GoatWorkspaceApp(UnboundGoatCoreClient())
                }
            } }
            try {
                val pairUi = ComposeWindowDriver(pairHost.clock)
                pairUi.settle(); pairUi.click("Library"); pairUi.click("Files"); pairUi.assertShows("Pair a machine to browse files")
                shot(pairUi, "files-pair", dark)
            } finally { pairHost.dispose(); pair.pause().stop().destroy() }
        }
    }
    private fun shot(ui: ComposeWindowDriver, name: String, dark: Boolean) {
        val metrics = Resources.getSystem().displayMetrics
        ui.writePng(ui.render(metrics.widthPixels, metrics.heightPixels), File("build/outputs/a2-library/$name-${if (dark) "dark" else "light"}.png"))
    }
}
