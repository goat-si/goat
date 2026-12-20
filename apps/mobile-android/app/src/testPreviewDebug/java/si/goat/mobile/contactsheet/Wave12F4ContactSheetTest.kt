package si.goat.mobile.contactsheet

import android.content.res.Resources
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.Surface
import androidx.compose.ui.Modifier
import java.io.File
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.features.bots.chat.GoatBotChatScreen
import si.goat.mobile.features.bots.chat.GoatBotFullFixtures
import si.goat.mobile.features.bots.chat.GoatBotFullService
import si.goat.mobile.features.bots.chat.GoatBotFullSnapshot
import si.goat.mobile.features.bots.chat.GoatBotFullViewModel
import si.goat.mobile.features.bots.chat.GoatBotTaskPeek
import si.goat.mobile.features.bots.chat.PreviewGoatBotFullService
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatTheme

/**
 * Headless Light and Dark renders of the two GOAT Bot Home states the Wave 12F3 review follow-up changed: a failed
 * Home action alerting over the sheet, and a task Peek whose messages failed to load.
 * Images land in build/outputs/w12f4-evidence/.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h1500dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class Wave12F4ContactSheetTest {
    private val outputDir = File("build/outputs/w12f4-evidence")
    private val written = mutableListOf<File>()

    @Test
    fun theHomeAlertAndTheFailedPeekRenderInLightAndDark() {
        outputDir.deleteRecursively()
        for (dark in listOf(false, true)) {
            capture("goatbot-home-action-alert", dark) { vm ->
                vm.openHomeSheet()
                val followed = vm.uiState.value.snapshot!!.followedThreads.first()
                vm.stopFollowingThread(followed.environmentId, followed.threadId)
            }
            // A task with no messages of its own, so the failed load is what the Peek shows (RN MobileBotPeek.tsx:352).
            capture("goatbot-peek-failed", dark, withoutLocalActivity = true) { vm ->
                vm.openHomeSheet()
                vm.openTaskPeek(vm.uiState.value.snapshot!!.workTasks.first().taskId)
            }
        }
        assertTrue(written.size == 4 && written.all { it.length() > 0 })
    }

    private fun failingBot(withoutLocalActivity: Boolean): GoatBotFullViewModel {
        val now = 1_766_102_400_000L
        val fixture = GoatBotFullFixtures.snapshot(now)
        val initial = if (!withoutLocalActivity) {
            fixture
        } else {
            fixture.copy(workTasks = fixture.workTasks.map { it.copy(activityPreview = emptyList()) })
        }
        val delegate = PreviewGoatBotFullService(initial = initial, clock = { now })
        val service = object : GoatBotFullService by delegate {
            override suspend fun stopFollowingThread(environmentId: String, threadId: String): M4CResult<GoatBotFullSnapshot> =
                M4CResult.Failure(M4CServiceError.Offline("Lost connection to the computer."))
            override suspend fun loadTaskPeek(taskId: String): M4CResult<GoatBotTaskPeek?> =
                M4CResult.Failure(M4CServiceError.Offline("Lost connection to the computer."))
        }
        return GoatBotFullViewModel(
            service = service,
            clock = { now },
            zone = java.time.ZoneId.of("UTC"),
            locale = java.util.Locale.US,
        ).also { it.load() }
    }

    private fun capture(
        name: String,
        dark: Boolean,
        withoutLocalActivity: Boolean = false,
        drive: (GoatBotFullViewModel) -> Unit,
    ) {
        val vm = failingBot(withoutLocalActivity)
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).create()
        val activity = controller.get()
        activity.setContent {
            GoatNativeTheme(darkTheme = dark) {
                Surface(color = GoatTheme.colors.screen, modifier = Modifier.fillMaxSize()) {
                    GoatBotChatScreen(viewModel = vm, onBack = {}, onOpenArtifact = null)
                }
            }
        }
        controller.start().resume().visible()
        val ui = ComposeWindowDriver()
        ui.settle()
        activity.window.decorView.findFocus()?.clearFocus()
        drive(vm)
        ui.settle()
        val metrics = Resources.getSystem().displayMetrics
        val file = File(outputDir, "headless-w12f4-$name-${if (dark) "dark" else "light"}.png")
        ui.writePng(ui.render(metrics.widthPixels, metrics.heightPixels), file)
        written += file
        controller.pause().stop().destroy()
    }
}
