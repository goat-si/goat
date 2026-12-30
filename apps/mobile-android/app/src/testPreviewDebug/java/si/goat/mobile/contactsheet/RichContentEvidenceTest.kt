package si.goat.mobile.contactsheet

import android.content.Intent
import android.content.res.Resources
import android.net.Uri
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Surface
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.test.core.app.ApplicationProvider
import java.io.File
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.DemoLaunch
import si.goat.mobile.app.MainActivity
import si.goat.mobile.core.auth.AppThemeMode
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.preview.PreviewArtifactFixtures
import si.goat.mobile.preview.PreviewRichContentHost
import si.goat.mobile.features.artifacts.ArtifactNoticeOverlay
import si.goat.mobile.features.artifacts.ArtifactsBrowser
import si.goat.mobile.features.artifacts.artifactViewerRoute
import si.goat.mobile.features.bots.chat.GoatBotChatScreen
import si.goat.mobile.features.bots.chat.GoatBotDelivery
import si.goat.mobile.features.bots.chat.GoatBotEntry
import si.goat.mobile.features.bots.chat.GoatBotFullFixtures
import si.goat.mobile.features.bots.chat.GoatBotFullViewModel
import si.goat.mobile.features.bots.chat.PreviewGoatBotFullService
import si.goat.mobile.features.richcontent.ProvideRichContent
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.features.richcontent.registerRichContentDestinations
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationHost
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatTheme

/** The artifact Library with its viewer, a thread and a bot that is writing, in both themes. Deleting an artifact asks first and removes it from the list. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class RichContentEvidenceTest {
    // Compose state written here posts to the main looper once Compose's snapshot observer runs. Run it
    // before Robolectric's reset drops it and leaves Compose's main dispatcher stuck for later classes.
    @org.junit.After
    fun drainMainLooper() {
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(16))
    }

    private val outputDir = File("build/outputs/a12-evidence")

    @Test
    fun richContentScreensRenderInLightAndDark() {
        outputDir.deleteRecursively()
        val themes = listOf(false, true)
        // The notice of a deleted artifact is one for the whole process, so the Library comes last.
        val shots = themes.flatMap { listOf(captureThread(it), captureBotChat(it)) } + themes.flatMap(::capture)
        assertTrue(shots.all { it.length() > 0 })
    }

    private fun shoot(ui: ComposeWindowDriver, name: String, dark: Boolean): File {
        ui.settle()
        val metrics = Resources.getSystem().displayMetrics
        return File(outputDir, "$name-${if (dark) "dark" else "light"}.png").also { ui.writePng(ui.render(metrics.widthPixels, metrics.heightPixels), it) }
    }

    private fun captureThread(dark: Boolean): File {
        val intent = Intent(ApplicationProvider.getApplicationContext(), MainActivity::class.java).putExtra(DemoLaunch.EXTRA_DEMO, true)
            .setData(Uri.parse("goat2-preview://threads/env-office/thread-m3b"))
        val controller = Robolectric.buildActivity(MainActivity::class.java, intent).setup()
        runBlocking { controller.get().activeCoreClient.updateAppTheme(if (dark) AppThemeMode.DARK else AppThemeMode.LIGHT) }
        val ui = ComposeWindowDriver()
        ui.settle()
        for (label in listOf("Dismiss without answering", "Decline")) ui.click(label)
        return shoot(ui, "thread", dark).also { controller.pause().stop().destroy() }
    }

    private fun captureBotChat(dark: Boolean): File {
        val now = 1_766_102_400_000L
        val entries = listOf(
            GoatBotEntry.User("u1", "Move the feed and the streaming Markdown off the main thread.", now - 60_000L, GoatBotDelivery.READ),
            GoatBotEntry.Bot("b1", "Done. Both run on a background dispatcher now.", now - 30_000L),
            GoatBotEntry.Bot("streaming-thr-main", "### Still writing\n- **48 ms** between two updates\n- Settled rows stay as they are", now),
        )
        val service = PreviewGoatBotFullService(GoatBotFullFixtures.snapshot(now).copy(activeRunId = "run-1", entries = entries), clock = { now })
        val chat = GoatBotFullViewModel(service, clock = { now }).apply { load() }
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        controller.get().setContent { GoatNativeTheme(darkTheme = dark) { Surface(color = GoatTheme.colors.screen) { GoatBotChatScreen(chat, onBack = {}, onOpenArtifact = null) } } }
        val ui = ComposeWindowDriver()
        ui.settle()
        ui.assertShows("Still writing")
        return shoot(ui, "bot-chat", dark).also { controller.pause().stop().destroy() }
    }

    private fun capture(dark: Boolean): List<File> {
        val preview = PreviewRichContentHost()
        val host = object : GoatRichContentHost by preview {}
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val activity = controller.get()
        activity.setContent {
            GoatNativeTheme(darkTheme = dark) {
                val navigator = remember {
                    GoatNavigator(
                        GoatNavigationState(),
                        GoatDestinationRegistry().apply {
                            registerRichContentDestinations(host)
                            register(GoatRouteName.Thread) { }
                        },
                    )
                }
                Box(Modifier.fillMaxSize()) {
                    GoatNavigationHost(navigator) { EvidenceHome(host, navigator) }
                    ArtifactNoticeOverlay(Modifier.align(Alignment.BottomCenter))
                }
            }
        }
        val ui = ComposeWindowDriver()
        ui.settle()
        val shots = mutableListOf<File>()
        fun shot(name: String) { shots += shoot(ui, name, dark) }
        try {
            ui.assertShows("Pinned")
            shot("06-library-artifacts")
            // The code artifact draws without a WebView, so its sheets still open under Robolectric.
            ui.click("Open retry_backoff.kt")
            ui.assertShows("of 1")
            shot("14-viewer-code")
            ui.click("More")
            ui.click("Delete")
            shot("15-viewer-delete-confirm")
            ui.click("Delete", occurrence = 0)
            ui.assertShows("Artifact deleted")
            if (ui.describeClickables().contains("Open retry_backoff.kt")) {
                throw AssertionError("The deleted artifact is still in the Library list")
            }
            shot("16-library-after-delete-notice")
        } catch (failure: AssertionError) {
            shoot(ui, "FAILED", dark)
            throw failure
        }
        controller.pause().stop().destroy()
        return shots
    }

    @Composable
    private fun EvidenceHome(host: GoatRichContentHost, navigator: GoatNavigator) {
        val scope = RichContentScope(
            host = host,
            environmentId = MACHINE,
            threadId = PreviewArtifactFixtures.DEMO_THREAD_ID,
            machineLabel = MACHINE_LABEL,
            onGenUiFollowUp = { _ -> },
            onGenUiComposerPrefill = { _ -> true },
            // Leave onGenUiOpenFile null and ThreadFile unregistered so open_file renders disabled in a12-genui-inputs.
        )
        // RN bumps the browser's refreshKey each time the Library regains focus (LibraryTabScreen.tsx:136-137).
        var refreshKey by remember { mutableIntStateOf(0) }
        val homeFocused = navigator.stack.isEmpty()
        LaunchedEffect(homeFocused) { if (homeFocused) refreshKey += 1 }
        Column(
            Modifier.fillMaxSize().background(GoatTheme.colors.screen).verticalScroll(rememberScrollState()).padding(16.dp),
        ) {
            ProvideRichContent(scope) {
                ArtifactsBrowser(
                    host = host,
                    environmentId = MACHINE,
                    machineLabel = MACHINE_LABEL,
                    connected = true,
                    connecting = false,
                    searchQuery = "",
                    refreshKey = refreshKey,
                    onOpenArtifact = { record -> navigator.navigate(artifactViewerRoute(MACHINE, MACHINE_LABEL, record.artifactId)) },
                    onOpenActions = { record ->
                        navigator.navigate(artifactViewerRoute(MACHINE, MACHINE_LABEL, record.artifactId, showActions = true))
                    },
                )
            }
        }
    }

    private companion object {
        const val MACHINE = "host-mac-lan"
        const val MACHINE_LABEL = "Mac mini"
    }
}

