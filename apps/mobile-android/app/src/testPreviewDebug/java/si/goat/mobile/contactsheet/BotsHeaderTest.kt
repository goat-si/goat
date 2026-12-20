package si.goat.mobile.contactsheet

import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.features.bots.tab.BotsTabHeaderTitle
import si.goat.mobile.features.bots.tab.BotsTabHeaderTrailing
import si.goat.mobile.designsystem.theme.GoatNativeTheme

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
class BotsHeaderTest {
    @Test fun emptyPillAndNewBotAreIndependentActions() {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val actions = mutableListOf<String>()
        controller.get().setContent { GoatNativeTheme {
            androidx.compose.foundation.layout.Column {
                BotsTabHeaderTitle(null, 0, 0, 0, false) { actions.add("machine") }
                BotsTabHeaderTrailing { actions.add("new") }
            }
        } }
        val ui = ComposeWindowDriver()
        ui.settle()
        ui.click("Pair machine")
        ui.click("New bot")
        assertEquals(listOf("machine", "new"), actions)
        controller.pause().stop().destroy()
    }
    @Test fun unregisteredPairingHasNoPillTapTarget() {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        controller.get().setContent { GoatNativeTheme {
            BotsTabHeaderTitle(null, 0, 0, 0, false, onClick = null)
        } }
        val ui = ComposeWindowDriver()
        ui.settle()
        assertFalse(ui.describeClickables().contains("Pair machine"))
        controller.pause().stop().destroy()
    }
}
