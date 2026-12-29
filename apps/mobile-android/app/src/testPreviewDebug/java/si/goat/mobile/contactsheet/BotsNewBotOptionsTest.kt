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
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.features.bots.BotCreationProfile
import si.goat.mobile.features.bots.GoatBotRosterClient
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.bots.tab.BotsNewBotSheet
import si.goat.mobile.designsystem.theme.GoatNativeTheme

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
class BotsNewBotOptionsTest {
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
