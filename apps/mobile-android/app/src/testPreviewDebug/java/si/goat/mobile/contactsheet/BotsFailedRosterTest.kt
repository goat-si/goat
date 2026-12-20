package si.goat.mobile.contactsheet

import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.*
import si.goat.mobile.ui.features.bots.BotsAlert
import si.goat.mobile.ui.features.bots.BotsScreen
import si.goat.mobile.ui.features.bots.BotsTabState
import si.goat.mobile.ui.theme.GoatNativeTheme

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
class BotsFailedRosterTest {
    @Test fun failedMemberCanShowErrorWithoutBotRoute() {
        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val client = PreviewGoatCoreClient()
        client.setPreviewBotRoster(client.botRoster.value.copy(phase = BotRosterPhase.FAILED,
            entries = listOf(BotRosterEntry("main", "GOAT", isMain = true), BotRosterEntry("helper", "Helper")), error = "Roster failed"))
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
        val state = BotsTabState(client, InMemoryFleetKeyValueStore(), scope, {}, { _, _ -> }, { true }, canOpenBot = { false })
        activity.get().setContent { GoatNativeTheme { BotsScreen(client, state, null, null) } }
        val ui = ComposeWindowDriver()
        ui.settle()
        assertFalse(ui.describeClickables().contains("Open GOAT"))
        ui.click("Open Helper")
        ui.assertShows("Roster failed")
        assertEquals(BotsAlert.Member("Helper", "Roster failed"), state.alert)
        scope.cancel()
        activity.pause().stop().destroy()
    }
}
