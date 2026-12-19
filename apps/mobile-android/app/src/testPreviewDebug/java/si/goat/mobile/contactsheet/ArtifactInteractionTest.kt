package si.goat.mobile.contactsheet

import androidx.activity.ComponentActivity
import androidx.compose.material3.Surface
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.ui.Modifier
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.core.PreviewGoatCoreClient
import si.goat.mobile.ui.features.library.ArtifactsBrowser
import si.goat.mobile.ui.features.library.ArtifactViewer
import si.goat.mobile.ui.theme.GoatNativeTheme

/** RN features/artifacts/ArtifactsBrowser.tsx:778-788 and :847-871. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class ArtifactInteractionTest {
    @Test fun unboundSessionShowsRnError() {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val host = DeterministicComposeHost(controller.get()) { GoatNativeTheme { Surface(Modifier.fillMaxSize()) {
                ArtifactsBrowser(null, "host", "Machine", true, false, "", {}, { _, _, _, _ -> })
            } } }
        try {
            val ui = ComposeWindowDriver(host.clock); ui.settle(); ui.assertShows("Could not load artifacts")
        } finally { host.dispose(); controller.pause().stop().destroy() }
    }

    @Test fun deleteDoesNotRunUntilConfirmed() {
        val client = PreviewGoatCoreClient()
        val record = runBlocking { client.listArtifacts("host").first() }
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val host = DeterministicComposeHost(controller.get()) { GoatNativeTheme { Surface(Modifier.fillMaxSize()) {
                ArtifactViewer(client, "host", "Machine", record, false, connected = true, onBack = {})
            } } }
        try {
            val ui = ComposeWindowDriver(host.clock); ui.settle(); ui.click("More"); ui.click("Delete")
            ui.assertShows("Delete ${record.title} and its")
            assertEquals(6, runBlocking { client.listArtifacts("host").size })
            ui.click("Delete")
            assertEquals(5, runBlocking { client.listArtifacts("host").size })
        } finally { host.dispose(); controller.pause().stop().destroy() }
    }
    @Test fun rowActionsOpenTheViewerMoreSheet() {
        val client = PreviewGoatCoreClient()
        val record = runBlocking { client.listArtifacts("host").first() }
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val host = DeterministicComposeHost(controller.get()) { GoatNativeTheme { Surface(Modifier.fillMaxSize()) {
            ArtifactViewer(client, "host", "Machine", record, true, connected = true, onBack = {})
        } } }
        try {
            val ui = ComposeWindowDriver(host.clock); ui.settle()
            ui.assertShows("Rename"); ui.assertShows("Star"); ui.assertShows("Delete")
        } finally { host.dispose(); controller.pause().stop().destroy() }
    }

    @Test @Config(qualifiers = "ko-w411dp-h891dp-xhdpi")
    fun koreanArtifactCopyUsesRnTranslations() {
        val client = PreviewGoatCoreClient()
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        var opened = false
        val host = DeterministicComposeHost(controller.get()) { GoatNativeTheme { Surface(Modifier.fillMaxSize()) {
            ArtifactsBrowser(client, "host", "Machine", true, false, "", {}, { _, _, _, _ -> opened = true })
        } } }
        try {
            val ui = ComposeWindowDriver(host.clock); ui.settle()
            ui.assertShows("Release report 열기")
            ui.click("Release report 열기")
            org.junit.Assert.assertTrue(opened)
        } finally { host.dispose(); controller.pause().stop().destroy() }
    }

}
