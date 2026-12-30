package si.goat.mobile.contactsheet

import androidx.activity.ComponentActivity
import androidx.compose.runtime.CompositionLocalProvider
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.core.transport.FleetSelectionStore
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.transport.InMemoryFleetKeyValueStore
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.navigation.*
import si.goat.mobile.features.library.memory.LibraryDestination
import si.goat.mobile.features.library.memory.LibrarySearchState
import si.goat.mobile.features.library.memory.LibrarySegment
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.components.fleet.LocalFleetSelectionStore

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class LibraryNavigationGateTest {
    private fun render(client: GoatCoreClient, registered: Boolean, fleet: FleetSelectionStore? = null, assertion: (ComposeWindowDriver, GoatNavigator) -> Unit) {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val registry = GoatDestinationRegistry()
        if (registered) {
            registry.register(GoatRouteName.SettingsEnvironmentNew) { }
            registry.register(GoatRouteName.ProjectFiles) { }
        }
        val navigator = GoatNavigator(GoatNavigationState(), registry)
        val search = LibrarySearchState().apply { segment = LibrarySegment.FILES }
        val host = DeterministicComposeHost(controller.get()) {
            GoatNativeTheme { CompositionLocalProvider(LocalGoatNavigator provides navigator, LocalFleetSelectionStore provides fleet) { LibraryDestination(client, search) } }
        }
        try { val ui = ComposeWindowDriver(host.clock); ui.settle(); assertion(ui, navigator) }
        finally { host.dispose(); controller.pause().stop().destroy() }
    }

    @Test fun allMachinesUsesSavedLibraryChoice() {
        val context = androidx.test.core.app.ApplicationProvider.getApplicationContext<android.content.Context>()
        val prefs = context.getSharedPreferences("library", android.content.Context.MODE_PRIVATE)
        prefs.edit().putString("goat.library.machine.v1", "host-cc03-ts").commit()
        try {
            render(PreviewGoatCoreClient(), false, FleetSelectionStore(InMemoryFleetKeyValueStore())) { ui, _ ->
                ui.assertShows("cc-03 (Linux Builder)")
            }
        } finally { prefs.edit().clear().commit() }
    }
}
