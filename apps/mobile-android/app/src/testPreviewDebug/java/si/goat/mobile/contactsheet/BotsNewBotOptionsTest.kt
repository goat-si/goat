package si.goat.mobile.contactsheet

import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.platform.ComposeView
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.features.bots.BotCreationCapabilities
import si.goat.mobile.features.bots.BotCreationProfile
import si.goat.mobile.features.bots.GoatBotRosterClient
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.bots.tab.BotsNewBotSheet
import si.goat.mobile.designsystem.theme.GoatNativeTheme

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
class BotsNewBotOptionsTest {
    @Test fun unsupportedControlsAreAbsent() {
        val preview = PreviewGoatCoreClient()
        val unsupported = object : GoatBotRosterClient by preview {
            override fun botCreationCapabilities(environmentId: String) = BotCreationCapabilities()
        }
        withSheet(unsupported) { ui, frames, _ ->
            frames()
            val actions = ui.describeClickables()
            assertFalse(actions.contains("Generate with AI"))
            assertFalse(actions.contains("Upload"))
            assertFalse(actions.contains("Clay"))
            assertFalse(actions.contains("Claude Sonnet 4"))
        }
    }

    @Test fun previewChoicesReachCreateProfile() {
        val preview = PreviewGoatCoreClient()
        withSheet(preview) { ui, frames, captured ->
            frames()
            ui.click("Clay"); Snapshot.sendApplyNotifications(); frames()
            ui.click("More"); Snapshot.sendApplyNotifications(); frames()
            ui.click("Claude Sonnet 4"); Snapshot.sendApplyNotifications(); frames()
            ui.click("Generate with AI"); Snapshot.sendApplyNotifications(); frames()
            ui.typeInto("Describe the bot face", "A helper")
            ui.click("Generate"); Snapshot.sendApplyNotifications(); frames()
            ui.click("Apply as bot face"); Snapshot.sendApplyNotifications(); frames()
            ui.click("Upload"); Snapshot.sendApplyNotifications(); frames()
            ui.assertShows("Choose image")
            ui.click("Square"); Snapshot.sendApplyNotifications(); frames()
            ui.click("Create")
            val profile = captured()
            assertNotNull(profile)
            assertEquals("#B4644A", profile!!.color)
            assertEquals("preview-sonnet", profile.modelId)
            assertEquals("square", profile.avatarCrop)
            assertTrue(profile.avatarImageUrl!!.startsWith("preview-avatar:"))
        }
    }

    @Test fun repeatedGenerateWhilePendingStartsOneRequest() {
        val preview = PreviewGoatCoreClient()
        val result = CompletableDeferred<String>()
        var calls = 0
        val delayed = object : GoatBotRosterClient by preview {
            override suspend fun generateBotAvatar(environmentId: String, prompt: String): String {
                calls++
                return result.await()
            }
        }
        withSheet(delayed) { ui, frames, _ ->
            frames()
            ui.click("Generate with AI"); Snapshot.sendApplyNotifications(); frames()
            ui.click("Generate"); Snapshot.sendApplyNotifications(); frames()
            runCatching { ui.click("Generate") }
            assertEquals(1, calls)
            result.complete("preview-avatar:test")
        }
    }

    private fun withSheet(service: GoatBotRosterClient, run: (ComposeWindowDriver, () -> Unit, () -> BotCreationProfile?) -> Unit) {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val clock = BroadcastFrameClock()
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined + clock)
        val recomposer = Recomposer(scope.coroutineContext)
        scope.launch { recomposer.runRecomposeAndApplyChanges() }
        val view = ComposeView(controller.get())
        var profile: BotCreationProfile? = null
        view.setParentCompositionContext(recomposer)
        view.setContent { GoatNativeTheme {
            BotsNewBotSheet("New bot", "Mac", false, null, onClose = {}, onCreate = { _, _, _ -> },
                service = service, environmentId = "host-mac-lan", onCreateProfile = { profile = it })
        } }
        controller.get().setContentView(view)
        val ui = ComposeWindowDriver()
        fun frames() { val start = System.nanoTime(); repeat(100) { clock.sendFrame(start + it * 16_000_000L); ui.settle(millis = 16) } }
        try { run(ui, ::frames) { profile } } finally { scope.cancel(); controller.pause().stop().destroy() }
    }
}
