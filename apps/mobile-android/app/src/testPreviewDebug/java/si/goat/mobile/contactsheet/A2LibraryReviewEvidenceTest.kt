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
    private class Store : SecureSecretStore {
        private val values = mutableMapOf<String, String>()
        override fun getString(key: String) = values[key]
        override fun putString(key: String, value: String): Boolean { values[key] = value; return true }
        override fun remove(key: String): Boolean { values.remove(key); return true }
        override fun contains(key: String) = key in values
    }
    @Test fun destinationOpensCachedViewerOfflineAndDisablesWrites() {
        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val preview = PreviewGoatCoreClient()
        val workspace = MutableStateFlow(preview.workspace.value.copy(
            hosts = preview.workspace.value.hosts.map { it.copy(isOnline = false) },
        ))
        var calls = 0
        val client = object : GoatCoreClient by preview, GoatArtifactsClient by preview, GoatArtifactCacheScope {
            override val workspace = workspace
            override fun artifactCacheScope(environmentId: String) = "test-pair"
            override suspend fun getArtifact(environmentId: String, id: String): ArtifactDetail {
                calls++
                return preview.getArtifact(environmentId, id)
            }
        }
        val cache = EncryptedArtifactCache(Store(), "fixture")
        val record = runBlocking {
            val detail = preview.getArtifact("host-mac-lan", "report")
            cache.writeList(listOf(detail.artifact))
            cache.writeDetail(detail)
            cache.writeText(detail.artifact.id, 2, preview.readArtifactText("host-mac-lan", "report", 2))
            detail.artifact
        }
        val route = GoatRoute.ArtifactViewer(GoatRouteParams(mapOf(
            "environmentId" to "host-mac-lan", "artifactId" to record.id, "machineLabel" to "Mac Studio",
        )))
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())
        val host = DeterministicComposeHost(activity.get()) {
            GoatNativeTheme {
                CompositionLocalProvider(LocalGoatNavigator provides navigator, LocalArtifactCacheFactory provides { _, _ -> cache }) {
                    ArtifactViewerDestination(client, route)
                }
            }
        }
        try {
            val ui = ComposeWindowDriver(host.clock); ui.settle()
            ui.assertShows("latest release"); ui.assertShows("Cached copy")
            ui.assertDisabled("Pin this version")
            ui.click("More")
            ui.assertDisabled("Rename"); ui.assertDisabled("Star"); ui.assertDisabled("Delete")
            assertEquals(0, calls)
        } finally { host.dispose(); activity.pause().stop().destroy() }
    }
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

            val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup()
            val cache = EncryptedArtifactCache(Store(), "fixture-pairing")
            val artifacts = preview as GoatArtifactsClient
            val record = runBlocking {
                val records = artifacts.listArtifacts("host-mac-lan")
                cache.writeList(records)
                val first = records.first()
                cache.writeDetail(artifacts.getArtifact("host-mac-lan", first.id))
                cache.writeText(first.id, first.latestVersion, artifacts.readArtifactText("host-mac-lan", first.id, first.latestVersion))
                first
            }
            val offline = DeterministicComposeHost(activity.get()) {
                GoatNativeTheme(darkTheme = dark) {
                    Surface(Modifier.fillMaxSize(), color = GoatTheme.colors.screen, contentColor = GoatTheme.colors.foreground) {
                        ArtifactsBrowser(artifacts, "host-mac-lan", "Mac Studio", false, false, "", null, null, cache)
                    }
                }
            }
            try {
                val ui = ComposeWindowDriver(offline.clock); ui.settle()
                ui.assertShows("Cached copy"); ui.assertShows(record.title)
                shot(ui, "artifacts-offline", dark)
            } finally { offline.dispose(); activity.pause().stop().destroy() }
            val viewerActivity = Robolectric.buildActivity(ComponentActivity::class.java).setup()
            val viewer = DeterministicComposeHost(viewerActivity.get()) {
                GoatNativeTheme(darkTheme = dark) {
                    ArtifactViewer(artifacts, "host-mac-lan", "Mac Studio", record, false, connected = false, onBack = {}, cache = cache)
                }
            }
            try {
                val ui = ComposeWindowDriver(viewer.clock); ui.settle()
                ui.assertShows("Cached copy"); ui.assertShows("latest release")
                shot(ui, "viewer-offline", dark)
            } finally { viewer.dispose(); viewerActivity.pause().stop().destroy() }
        }
    }
    private fun shot(ui: ComposeWindowDriver, name: String, dark: Boolean) {
        val metrics = Resources.getSystem().displayMetrics
        ui.writePng(ui.render(metrics.widthPixels, metrics.heightPixels),
            File("build/outputs/a2-library/$name-${if (dark) "dark" else "light"}.png"))
    }
}
