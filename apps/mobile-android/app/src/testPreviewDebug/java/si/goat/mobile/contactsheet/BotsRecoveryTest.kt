package si.goat.mobile.contactsheet

import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.features.bots.tab.BotsConnectionStrip
import si.goat.mobile.designsystem.theme.GoatNativeTheme

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
class BotsRecoveryTest {
    @Test fun unavailableManagementHasNoActionButRetryRemainsAvailable() {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        controller.get().setContent { GoatNativeTheme {
            androidx.compose.foundation.layout.Column {
                BotsConnectionStrip("Offline", "Detail", true, "Manage machines", null)
                BotsConnectionStrip("Failed", "Detail", false, "Try again") { }
            }
        } }
        val ui = ComposeWindowDriver()
        ui.settle()
        val actions = ui.describeClickables()
        assertFalse(actions.contains("Manage machines"))
        assertTrue(actions.contains("Try again"))
        controller.pause().stop().destroy()
    }
}
