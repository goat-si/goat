package si.goat.mobile.contactsheet

import android.content.res.Resources
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.Surface
import androidx.compose.ui.Modifier
import java.io.File
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.core.rpc.UnboundGoatCoreClient
import si.goat.mobile.features.library.memory.LibraryScreen
import si.goat.mobile.features.library.memory.LibrarySearchState
import si.goat.mobile.features.library.memory.LibrarySegment
import si.goat.mobile.features.library.memory.LibraryTabHeaderTrailing
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationHost
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator

/** RN features/workspace/LibraryTabScreen.tsx:325-448,547-627. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class LibraryContactSheetTest {
    @Test
    fun libraryStatesRenderInBothThemes() {
        for (dark in listOf(false, true)) {
            capture("memory", dark, PreviewGoatCoreClient(), LibrarySearchState(), "Memory")
            capture("files", dark, PreviewGoatCoreClient(), LibrarySearchState().apply {
                segment = LibrarySegment.FILES
            }, "goat2")
            capture("filter", dark, PreviewGoatCoreClient(), LibrarySearchState().apply {
                segment = LibrarySegment.FILES
                toggleSearch()
            }, "Filter projects by name or path")
            capture("pair", dark, UnboundGoatCoreClient(), LibrarySearchState().apply {
                segment = LibrarySegment.FILES
            }, "Pair a machine to browse files")
        }
    }

    private fun capture(name: String, dark: Boolean, client: GoatCoreClient, search: LibrarySearchState, expected: String) {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val activity = controller.get()
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())
        activity.setContent {
            GoatNativeTheme(darkTheme = dark) {
                GoatNavigationHost(navigator) {
                    Surface(modifier = Modifier.fillMaxSize()) {
                        Column {
                            LibraryTabHeaderTrailing(search)
                            LibraryScreen(coreClient = client, search = search, onOpenPairing = {}, onOpenArtifact = { _, _, _, _ -> })
                        }
                    }
                }
            }
        }
        val ui = ComposeWindowDriver()
        ui.settle()
        ui.assertShows(expected)
        val metrics = Resources.getSystem().displayMetrics
        val theme = if (dark) "dark" else "light"
        ui.writePng(ui.render(metrics.widthPixels, metrics.heightPixels), File("build/outputs/library/$name-$theme.png"))
        controller.pause().stop().destroy()
    }
}
