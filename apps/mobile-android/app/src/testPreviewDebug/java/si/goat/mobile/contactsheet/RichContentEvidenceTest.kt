package si.goat.mobile.contactsheet

import android.content.res.Resources
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.MutableState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import java.io.File
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.preview.PreviewArtifactFixtures
import si.goat.mobile.preview.PreviewRichContentHost
import si.goat.mobile.features.artifacts.ArtifactNoticeOverlay
import si.goat.mobile.features.artifacts.ArtifactsBrowser
import si.goat.mobile.features.artifacts.artifactViewerRoute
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

/** Deleting an artifact in its viewer asks first and removes it from the Library list, in both themes. */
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

    private enum class Section {
        LIBRARY,
    }

    @Test
    fun richContentScreensRenderInLightAndDark() {
        outputDir.deleteRecursively()
        val shots = listOf(false, true).flatMap { dark -> capture(dark) }
        assertTrue(shots.all { it.second.length() > 0 })
    }

    private fun capture(dark: Boolean): List<Pair<String, File>> {
        val preview = PreviewRichContentHost()
        val host = object : GoatRichContentHost by preview {}
        val section = mutableStateOf(Section.LIBRARY)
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
                    GoatNavigationHost(navigator) { EvidenceHome(section, host, navigator) }
                    ArtifactNoticeOverlay(Modifier.align(Alignment.BottomCenter))
                }
            }
        }
        val ui = ComposeWindowDriver()
        ui.settle()
        val suffix = if (dark) "dark" else "light"
        val metrics = Resources.getSystem().displayMetrics
        val shots = mutableListOf<Pair<String, File>>()
        fun shot(name: String) {
            ui.settle()
            val file = File(outputDir, "$name-$suffix.png")
            ui.writePng(ui.render(metrics.widthPixels, metrics.heightPixels), file)
            shots += "$name-$suffix" to file
        }
        fun show(next: Section, name: String, expect: String) {
            section.value = next
            ui.settle()
            ui.assertShows(expect)
            shot(name)
        }
        try {
            show(Section.LIBRARY, "06-library-artifacts", "Pinned")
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
            ui.writePng(ui.render(metrics.widthPixels, metrics.heightPixels), File(outputDir, "FAILED-$suffix.png"))
            throw failure
        }
        controller.pause().stop().destroy()
        return shots
    }

    @Composable
    private fun EvidenceHome(section: MutableState<Section>, host: GoatRichContentHost, navigator: GoatNavigator) {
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
                when (section.value) {
                    Section.LIBRARY -> ArtifactsBrowser(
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
    }

    private companion object {
        const val MACHINE = "host-mac-lan"
        const val MACHINE_LABEL = "Mac mini"

    }
}

