package si.goat.mobile.contactsheet

import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import org.junit.Assert.assertFalse
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.features.bots.BotRosterEntry
import si.goat.mobile.features.bots.BotRosterCore
import si.goat.mobile.features.bots.tab.BotsRosterContent
import si.goat.mobile.designsystem.theme.GoatNativeTheme

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
class BotsRefreshTest {
    @Test fun retainedRosterCannotBeActedOnWhileRefreshing() {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val bots = (0..4).map { BotRosterEntry("$it", "Bot $it", isMain = it == 0) }
        controller.get().setContent { GoatNativeTheme {
            BotsRosterContent(BotRosterCore.sections(bots, null, false), "Mac", 0, false, enabled = false,
                onOpen = {}, onPin = {}, onUnpin = {}, onToggleShowAll = {})
        } }
        val ui = ComposeWindowDriver()
        ui.settle()
        assertFalse(ui.describeClickables().contains("Pin Bot 3"))
        controller.pause().stop().destroy()
    }
    @Test fun unregisteredBotRouteHasNoRosterTapTargets() {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val bots = (0..4).map { BotRosterEntry("$it", "Bot $it", isMain = it == 0) }
        controller.get().setContent { GoatNativeTheme {
            BotsRosterContent(BotRosterCore.sections(bots, null, false), "Mac", 0, false, canOpenBot = false,
                onOpen = {}, onPin = {}, onUnpin = {}, onToggleShowAll = {})
        } }
        val ui = ComposeWindowDriver()
        ui.settle()
        val actions = ui.describeClickables()
        assertFalse(actions.contains("Open Bot"))
        controller.pause().stop().destroy()
    }
}
