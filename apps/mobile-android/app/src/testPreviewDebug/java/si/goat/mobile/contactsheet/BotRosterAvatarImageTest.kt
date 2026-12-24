package si.goat.mobile.contactsheet

import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.unit.dp
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertTrue
import org.junit.Assert.assertFalse
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.features.bots.BotRosterEntry
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.bots.tab.BotRosterAvatar
import si.goat.mobile.designsystem.theme.GoatNativeTheme

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
class BotRosterAvatarImageTest {
    @OptIn(ExperimentalComposeUiApi::class)
    @Test fun rosterDisplaysAvailableImageInsteadOfFace() {
        val client = PreviewGoatCoreClient()
        val environment = client.botRoster.value.environmentId!!
        val image = runBlocking { client.generateBotAvatar(environment, "A helper") }
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        var entry by mutableStateOf(BotRosterEntry("a", "Helper", avatar = "bean", avatarImageUrl = image))
        controller.get().setContent { GoatNativeTheme {
            BotRosterAvatar(entry, 66.dp, false, false, client, environment)
        } }
        val ui = ComposeWindowDriver()
        fun owners(view: View): List<ViewRootForTest> = when (view) {
            is ViewRootForTest -> listOf(view)
            is ViewGroup -> (0 until view.childCount).flatMap { owners(view.getChildAt(it)) }
            else -> emptyList()
        }
        fun imageShown() = ui.rootViews().flatMap(::owners).any { owner ->
            owner.measureAndLayoutForTest()
            owner.semanticsOwner.getAllSemanticsNodes(mergingEnabled = false)
                .any { it.config.getOrNull(SemanticsProperties.TestTag) == "bot-avatar-image" }
        }
        var attempts = 0
        while (!imageShown() && attempts++ < 30) ui.settle(millis = 100)
        assertTrue("Roster image node was not rendered", imageShown())
        entry = entry.copy(avatarImageUrl = null)
        ui.settle()
        assertFalse("Clearing the image must restore the face", imageShown())
        controller.pause().stop().destroy()
    }
}
