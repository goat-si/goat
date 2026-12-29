package si.goat.mobile.contactsheet

import android.content.Intent
import android.content.res.Resources
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.Surface
import androidx.compose.ui.Modifier
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.DemoLaunch
import si.goat.mobile.app.MainActivity
import si.goat.mobile.core.auth.AppThemeMode
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.bots.chat.GoatBotChatScreen
import si.goat.mobile.features.bots.chat.GoatBotDelivery
import si.goat.mobile.features.bots.chat.GoatBotEntry
import si.goat.mobile.features.bots.chat.GoatBotFullSnapshot
import si.goat.mobile.features.bots.chat.GoatBotFullViewModel
import si.goat.mobile.features.bots.chat.PreviewGoatBotFullService
import java.io.File
import java.time.Duration
import java.time.ZoneId
import java.util.Locale

/**
 * Headless Light and Dark Robolectric screenshots for Android Perf Wave 1 PR evidence:
 * - Populated Thread Detail screen (with streaming markdown & work fold)
 * - Populated GOAT Bot Chat screen (with streaming tail isolated from settled rows)
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class AndroidPerfWave1EvidenceRenderTest {

    private val outDir = File("build/outputs/wave1-evidence").apply { mkdirs() }

    @Test
    fun renderThreadDetailLightAndDarkHeadless() {
        val metrics = Resources.getSystem().displayMetrics
        for (theme in listOf(AppThemeMode.LIGHT, AppThemeMode.DARK)) {
            val intent = Intent(ApplicationProvider.getApplicationContext(), MainActivity::class.java)
                .putExtra(DemoLaunch.EXTRA_DEMO, true)
            val controller = Robolectric.buildActivity(MainActivity::class.java, intent).setup()
            val activity = controller.get()
            try {
                runBlocking { activity.activeCoreClient.updateAppTheme(theme) }
                val ui = ComposeWindowDriver()
                ui.settle()
                ui.click("Threads")
                ui.click("M3-B Android 4-screen interactive MVP")
                ui.click("Dismiss without answering")
                ui.click("Decline")
                ui.settle()
                val out = File(outDir, "headless-thread-${theme.name.lowercase()}.png")
                ui.writePng(ui.render(metrics.widthPixels, metrics.heightPixels), out)
                assertTrue("Expected non-empty thread screenshot ${out.path}", out.length() > 1_000L)
            } finally {
                controller.pause().stop().destroy()
            }
        }
    }

    @Test
    fun renderBotChatLightAndDarkHeadless() {
        val now = 1_766_102_400_000L
        for (dark in listOf(false, true)) {
            val snapshot = GoatBotFullSnapshot(
                botName = "GOAT Bot",
                machineName = "Mac Studio",
                isOnline = true,
                activeRunId = "run-live",
                entries = listOf(
                    GoatBotEntry.User(
                        id = "u1",
                        text = "Move feed projection and streaming markdown off the Android Main thread.",
                        createdAtMillis = now - 60_000L,
                        delivery = GoatBotDelivery.READ,
                        readTimeLabel = "9:48 AM",
                    ),
                    GoatBotEntry.Bot(
                        id = "b1",
                        text = "Done — feed projection, Markdown parsing, inbound deltas, diagnostics redaction, and bot chat tail isolation all run off Main.",
                        createdAtMillis = now - 30_000L,
                    ),
                    GoatBotEntry.Bot(
                        id = "streaming-thr-main",
                        text = "### Live Tail\n- **48ms** throttle before Rust FFI\n- Background `limitedParallelism(1)` projection",
                        createdAtMillis = now,
                    ),
                ),
                routines = emptyList(),
            )
            val vm = GoatBotFullViewModel(
                service = PreviewGoatBotFullService(initial = snapshot, clock = { now }),
                clock = { now },
                zone = ZoneId.of("UTC"),
                locale = Locale.US,
            )
            vm.load()
            val controller = Robolectric.buildActivity(ComponentActivity::class.java).create()
            val activity = controller.get()
            activity.setContent {
                GoatNativeTheme(darkTheme = dark) {
                    Surface(
                        color = GoatTheme.colors.screen,
                        modifier = Modifier.fillMaxSize(),
                    ) {
                        GoatBotChatScreen(
                            viewModel = vm,
                            onBack = {},
                            onOpenArtifact = { _, _ -> },
                        )
                    }
                }
            }
            controller.start().resume().visible()
            repeat(5) {
                shadowOf(android.os.Looper.getMainLooper()).idleFor(Duration.ofMillis(30L))
            }
            val view = activity.window.decorView
            assertTrue("Bot chat view must have size", view.width > 0 && view.height > 0)
            val bmp = android.graphics.Bitmap.createBitmap(view.width, view.height, android.graphics.Bitmap.Config.ARGB_8888)
            view.draw(android.graphics.Canvas(bmp))
            val out = File(outDir, "headless-botchat-${if (dark) "dark" else "light"}.png")
            out.outputStream().use { bmp.compress(android.graphics.Bitmap.CompressFormat.PNG, 100, it) }
            assertTrue("Expected non-empty bot chat screenshot ${out.path}", out.length() > 1_000L)
            controller.pause().stop().destroy()
            shadowOf(android.os.Looper.getMainLooper()).idleFor(Duration.ofMillis(50L))
        }
    }
}
