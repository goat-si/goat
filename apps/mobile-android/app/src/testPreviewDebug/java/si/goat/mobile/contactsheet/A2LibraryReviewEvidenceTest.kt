package si.goat.mobile.contactsheet

import android.content.res.Resources
import androidx.activity.ComponentActivity
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.Surface
import androidx.compose.ui.Modifier
import java.io.File
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.flow.MutableStateFlow
import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.core.*
import si.goat.mobile.cutover.SecureSecretStore
import si.goat.mobile.navigation.*
import si.goat.mobile.ui.components.fleet.LocalFleetSelectionStore
import si.goat.mobile.ui.features.library.*
import si.goat.mobile.ui.theme.GoatNativeTheme
import si.goat.mobile.ui.theme.GoatTheme

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class A2LibraryReviewEvidenceTest {
    @Test fun remoteAndOfflineStates() {
        for (dark in listOf(false, true)) {
            val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
            val preview = PreviewGoatCoreClient()
            val fleet = FleetSelectionStore(InMemoryFleetKeyValueStore()).apply { select("remote-preview") }
            val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())
            val search = LibrarySearchState().apply { segment = LibrarySegment.FILES }
            val remote = DeterministicComposeHost(controller.get()) {
                GoatNativeTheme(darkTheme = dark) {
                    Surface(Modifier.fillMaxSize(), color = GoatTheme.colors.screen, contentColor = GoatTheme.colors.foreground) {
                        CompositionLocalProvider(LocalFleetSelectionStore provides fleet, LocalGoatNavigator provides navigator) {
                            LibraryDestination(preview, search)
                        }
                    }
                }
            }
            try {
                val ui = ComposeWindowDriver(remote.clock); ui.settle()
                ui.assertShows("Remote preview"); ui.assertShows("Files are not available for this machine.")
                shot(ui, "remote-selected", dark)
            } finally { remote.dispose(); controller.pause().stop().destroy() }

        }
    }
    private fun shot(ui: ComposeWindowDriver, name: String, dark: Boolean) {
        val metrics = Resources.getSystem().displayMetrics
        ui.writePng(ui.render(metrics.widthPixels, metrics.heightPixels),
            File("build/outputs/a2-library/$name-${if (dark) "dark" else "light"}.png"))
    }
}
