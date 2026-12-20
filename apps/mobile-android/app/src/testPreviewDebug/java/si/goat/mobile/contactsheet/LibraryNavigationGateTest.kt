package si.goat.mobile.contactsheet

import androidx.activity.ComponentActivity
import androidx.compose.runtime.CompositionLocalProvider
import kotlinx.coroutines.flow.MutableStateFlow
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.core.transport.FleetSelectionStore
import si.goat.mobile.features.bots.GoatBotLibraryClient
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.library.GoatLibraryClient
import si.goat.mobile.core.transport.InMemoryFleetKeyValueStore
import si.goat.mobile.features.library.LibraryPhoneCapabilities
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.core.rpc.UnboundGoatCoreClient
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

    @Test fun allMachinesFallsBackToOnlineMachineBeforeOfflineActiveHost() {
        val context = androidx.test.core.app.ApplicationProvider.getApplicationContext<android.content.Context>()
        val prefs = context.getSharedPreferences("library", android.content.Context.MODE_PRIVATE)
        prefs.edit().clear().commit()
        val preview = PreviewGoatCoreClient()
        val snapshot = preview.workspace.value
        val hosts = snapshot.hosts.mapIndexed { index, host -> host.copy(isOnline = index == 1, isActive = index == 0) }
        val client = object : GoatCoreClient by preview {
            override val workspace = MutableStateFlow(snapshot.copy(hosts = hosts))
        }
        render(client, false, FleetSelectionStore(InMemoryFleetKeyValueStore())) { ui, _ ->
            ui.assertShows("cc-03 (Linux Builder)")
        }
    }

    @Test fun sharedRemoteSelectionStaysSelectedInDestination() {
        val fleet = FleetSelectionStore(InMemoryFleetKeyValueStore()).apply { select("remote-preview") }
        render(PreviewGoatCoreClient(), false, fleet) { ui, _ ->
            ui.assertShows("Remote preview")
            ui.assertShows("Files are not available for this machine.")
        }
    }

    @Test fun pairingControlsFollowRegistry() {
        render(UnboundGoatCoreClient(), false) { ui, _ ->
            assertFalse(ui.describeClickables().contains("Pair machine"))
            assertFalse(ui.describeClickables().contains("Scan QR code"))
        }
        render(UnboundGoatCoreClient(), true) { ui, navigator ->
            ui.assertShows("Pair a machine to browse files")
            assertTrue(ui.describeClickables().contains("Pair machine"))
            assertTrue(ui.describeClickables().contains("Scan QR code"))
            ui.click("Scan QR code")
            assertTrue(navigator.topRoute?.name == GoatRouteName.SettingsEnvironmentNew)
        }
    }

    @Test fun projectRowsAreClickableOnlyForRegisteredRoute() {
        render(PreviewGoatCoreClient(), false) { ui, _ -> ui.assertShows("goat2"); assertFalse(ui.describeClickables().contains("Browse goat2")) }
        render(PreviewGoatCoreClient(), true) { ui, navigator ->
            ui.assertShows("goat2"); assertTrue(ui.describeClickables().contains("Browse goat2"))
            ui.click("Browse goat2")
            val route = navigator.topRoute as GoatRoute.ProjectFiles
            assertTrue(route.projectId == "goat2" && route.cwd == "/work/goat2" && route.projectName == "goat2")
        }
    }

    @Test fun machinePickerContainsMachinesButNoAllMachinesChoice() {
        render(PreviewGoatCoreClient(), false) { ui, _ ->
            ui.click("Library machine, Mac Studio (Office). Double tap to change.")
            ui.assertShows("cc-03 (Linux Builder)")
            assertFalse(ui.describeClickables().contains("All machines"))
        }
    }

    @Test @Config(qualifiers = "ko-w411dp-h891dp-xhdpi")
    fun botLibraryUsesRnKoreanCopy() {
        render(PreviewGoatCoreClient(), false) { ui, _ ->
            ui.assertShows("GOAT Bot의 파일 검색")
            ui.assertShows("이 컴퓨터에서 모든 봇이 저장한 파일이에요.")
        }
    }

    @Test fun botLibraryRequiresCapability() {
        val preview = PreviewGoatCoreClient()
        val unsupported = object : GoatCoreClient by preview, GoatLibraryClient, GoatBotLibraryClient by preview {
            override val libraryProjects = preview.libraryProjects
            override val libraryPhoneCapabilities = MutableStateFlow(mapOf("host-mac-lan" to LibraryPhoneCapabilities(supportsBotLibrary = false)))
        }
        render(unsupported, false) { ui, _ -> assertFalse(ui.describeClickables().contains("Search GOAT Bot")) }
        render(preview, false) { ui, _ -> ui.assertShows("Search GOAT Bot's files") }
    }
}
