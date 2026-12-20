package si.goat.mobile.contactsheet

import android.content.Intent
import androidx.test.core.app.ApplicationProvider
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.DemoLaunch
import si.goat.mobile.app.MainActivity
import si.goat.mobile.features.bots.BotRosterPhase
import si.goat.mobile.preview.PreviewGoatCoreClient

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
class BotsCatalogLoadingTest {
    @Test fun loadingCatalogShowsSkeletonBeforePairingCard() {
        val intent = Intent(ApplicationProvider.getApplicationContext(), MainActivity::class.java).putExtra(DemoLaunch.EXTRA_DEMO, true)
        val controller = Robolectric.buildActivity(MainActivity::class.java, intent).setup()
        val client = controller.get().activeCoreClient as PreviewGoatCoreClient
        val ui = ComposeWindowDriver(); ui.settle(); ui.click("Bots")
        client.setPreviewWorkspace(client.workspace.value.copy(hosts = emptyList(), isLoading = true))
        client.setPreviewBotRoster(client.botRoster.value.copy(entries = emptyList(), catalogLoading = true, phase = BotRosterPhase.PENDING, reading = true))
        ui.assertShows("Syncing your bots and recent activity.")
        check(!ui.describeClickables().contains("Scan pairing QR code"))
        controller.pause().stop().destroy()
    }
}
