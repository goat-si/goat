package si.goat.mobile.contactsheet

import android.content.res.Resources
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.Rect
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
import si.goat.mobile.core.MessageAttachmentRef
import si.goat.mobile.core.PreviewArtifactFixtures
import si.goat.mobile.core.PreviewRichContentHost
import si.goat.mobile.core.TurnArtifactTarget
import si.goat.mobile.features.artifacts.ArtifactNoticeOverlay
import si.goat.mobile.features.artifacts.ArtifactsBrowser
import si.goat.mobile.features.artifacts.artifactViewerRoute
import si.goat.mobile.features.richcontent.ProvideRichContent
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.features.richcontent.TurnArtifactChips
import si.goat.mobile.features.richcontent.markdown.RichMarkdownDocument
import si.goat.mobile.features.richcontent.media.MessageAttachmentList
import si.goat.mobile.features.richcontent.registerRichContentDestinations
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationHost
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.ui.theme.GoatNativeTheme
import si.goat.mobile.ui.theme.GoatTheme

/**
 * Lane A12 evidence: the rich renderers, artifact chips, attachments, the Library artifacts browser and the
 * artifact viewer with its sheets, Light and Dark, on the preview host's demo data. The feed and Library hosts
 * belong to lanes A2 and A3, so this test mounts the A12 composables the way those one-line hooks will, inside
 * the real navigator with the A12 routes registered, and opens every screen by clicking like a person.
 * Images land in build/outputs/a12-evidence/. WebViews (live-html, MCP app) do not draw under Robolectric, so
 * the live-html shot shows only the card chrome.
 */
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
        TEXT,
        CHART,
        LIVE,
        MEDIA,
        LIBRARY,
        GENUI_LAYOUT,
        GENUI_DISPLAY,
        GENUI_INPUTS,
        GENUI_STREAMING_SKELETON,
        GENUI_STREAMING_PREVIEW,
        GENUI_INVALID_FALLBACK,
        GENUI_OVER_BUDGET,
    }

    @Test
    fun richContentScreensRenderInLightAndDark() {
        outputDir.deleteRecursively()
        val shots = listOf(false, true).flatMap { dark -> capture(dark) }
        assertTrue(shots.all { it.second.length() > 0 })
        for (theme in listOf("light", "dark")) {
            writeSheet(shots.filter { it.first.endsWith("-$theme") }, File(outputDir, "a12-contact-sheet-$theme.png"))
        }
    }

    private fun capture(dark: Boolean): List<Pair<String, File>> {
        val host = PreviewRichContentHost()
        val section = mutableStateOf(Section.TEXT)
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val activity = controller.get()
        activity.setContent {
            GoatNativeTheme(darkTheme = dark) {
                val navigator = remember {
                    GoatNavigator(GoatNavigationState(), GoatDestinationRegistry().apply { registerRichContentDestinations(host) })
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
        fun back() {
            activity.onBackPressedDispatcher.onBackPressed()
            ui.settle()
        }
        fun openArtifact(title: String, name: String) {
            ui.click("Open $title")
            ui.assertShows("of 1")
            shot(name)
            back()
        }

        try {
            show(Section.TEXT, "01-feed-text-code-mermaid", "Release checklist")
            show(Section.CHART, "02-feed-chart-json", "Weekly token use")
            show(Section.MEDIA, "04-feed-image-chips-attachments", "build-notes.md")
            ui.click("build-notes.md")
            ui.assertShows("Build notes")
            shot("05-attachment-file-screen")
            back()
            show(Section.LIBRARY, "06-library-artifacts", "Pinned")
            ui.click("Open Release readiness report")
            ui.assertShows("of 3")
            shot("07-viewer-markdown")
            ui.click("Source")
            shot("08-viewer-source")
            ui.click("Versions")
            shot("09-viewer-versions-sheet")
            ui.dismissTopmost()
            ui.click("Share")
            shot("10-viewer-share-sheet")
            ui.dismissTopmost()
            ui.click("More")
            shot("11-viewer-more-sheet")
            ui.dismissTopmost()
            back()
            openArtifact("Weekly token use", "12-viewer-chart")
            openArtifact("Pairing flow", "13-viewer-mermaid")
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
            // GenUI native card evidence shots (zero WebView, before Section.LIVE).
            show(Section.GENUI_LAYOUT, "a12-genui-layout", "Release layout")
            ui.click("Dismiss")
            ui.assertShows("Restore")
            shot("a12-genui-dismissed")
            show(Section.GENUI_DISPLAY, "a12-genui-display", "Gate telemetry")
            show(Section.GENUI_INPUTS, "a12-genui-inputs", "Release controls")
            show(Section.GENUI_STREAMING_SKELETON, "a12-genui-streaming-skeleton", "Deploy plan - Preparing")
            show(Section.GENUI_STREAMING_PREVIEW, "a12-genui-streaming-preview", "Streaming preview")
            show(Section.GENUI_INVALID_FALLBACK, "a12-genui-invalid-fallback", "Genui")
            show(Section.GENUI_OVER_BUDGET, "a12-genui-over-budget", "Earlier cards (8 of 8 budget used)")
            // Last: once a Robolectric WebView is in the composition, later state changes stop recomposing.
            show(Section.LIVE, "03-feed-live-html", "Latency")
        } catch (failure: AssertionError) {
            ui.writePng(ui.render(metrics.widthPixels, metrics.heightPixels), File(outputDir, "FAILED-$suffix.png"))
            throw failure
        }
        controller.pause().stop().destroy()
        return shots
    }

    @Composable
    private fun EvidenceHome(section: MutableState<Section>, host: PreviewRichContentHost, navigator: GoatNavigator) {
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
                    Section.TEXT -> RichMarkdownDocument(TEXT_MARKDOWN)
                    Section.CHART -> RichMarkdownDocument(CHART_MARKDOWN)
                    Section.LIVE -> RichMarkdownDocument(LIVE_MARKDOWN)
                    Section.GENUI_LAYOUT -> RichMarkdownDocument(GenUiEvidenceFixtures.LAYOUT_MARKDOWN)
                    Section.GENUI_DISPLAY -> RichMarkdownDocument(GenUiEvidenceFixtures.DISPLAY_MARKDOWN)
                    Section.GENUI_INPUTS -> RichMarkdownDocument(GenUiEvidenceFixtures.INPUTS_MARKDOWN)
                    Section.GENUI_STREAMING_SKELETON -> RichMarkdownDocument(GenUiEvidenceFixtures.STREAMING_SKELETON_MARKDOWN, streaming = true)
                    Section.GENUI_STREAMING_PREVIEW -> RichMarkdownDocument(GenUiEvidenceFixtures.STREAMING_PREVIEW_MARKDOWN, streaming = true)
                    Section.GENUI_INVALID_FALLBACK -> RichMarkdownDocument(GenUiEvidenceFixtures.INVALID_FALLBACK_MARKDOWN)
                    Section.GENUI_OVER_BUDGET -> RichMarkdownDocument(GenUiEvidenceFixtures.OVER_BUDGET_MARKDOWN)
                    Section.MEDIA -> {
                        RichMarkdownDocument(IMAGE_MARKDOWN)
                        TurnArtifactChips(CHIPS)
                        MessageAttachmentList(ATTACHMENTS)
                    }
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

    /** One sheet per theme at half size, four columns, labelled. */
    private fun writeSheet(shots: List<Pair<String, File>>, file: File) {
        val thumbs = shots.sortedBy { it.first }.map { (name, png) -> name to BitmapFactory.decodeFile(png.absolutePath) }
        val columns = 4
        val rows = (thumbs.size + columns - 1) / columns
        val width = thumbs.first().second.width / 2
        val height = thumbs.first().second.height / 2
        val label = 28
        val sheet = Bitmap.createBitmap(columns * width, rows * (height + label), Bitmap.Config.ARGB_8888)
        val canvas = Canvas(sheet)
        canvas.drawColor(Color.rgb(40, 40, 40))
        val paint = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = Color.WHITE; textSize = label * 0.65f }
        thumbs.forEachIndexed { index, (name, bitmap) ->
            val left = (index % columns) * width
            val top = (index / columns) * (height + label)
            canvas.drawText(name, left + 6f, top + label * 0.72f, paint)
            canvas.drawBitmap(bitmap, null, Rect(left, top + label, left + width, top + label + height), null)
        }
        ComposeWindowDriver().writePng(sheet, file)
    }

    private companion object {
        const val MACHINE = "host-mac-lan"
        const val MACHINE_LABEL = "Mac mini"
        val TEXT_MARKDOWN = """
            ## Release checklist

            The **preview** build is green. Open questions are in the *notes* and `build-notes.md`.

            | Check | State |
            |---|---|
            | Unit tests | passing |
            | Signing | pending |

            ```kotlin
            fun nextDelayMs(attempt: Int): Long = 500L shl attempt.coerceAtMost(5)
            ```

            ```mermaid
            flowchart LR
              Phone --> Pair[Pair code]
              Pair --> Mac
            ```
        """.trimIndent()
        val CHART_MARKDOWN = "Token use this week:\n\n```chart-json\n" +
            """{"type":"bar","title":"Weekly token use","xKey":"day","valueKey":"tokens","yLabel":"Tokens","data":[{"day":"Mon","tokens":42000},{"day":"Tue","tokens":51000},{"day":"Wed","tokens":38000},{"day":"Thu","tokens":64000},{"day":"Fri","tokens":57000}]}""" +
            "\n```"
        val LIVE_MARKDOWN = "```live-html title=\"Latency\"\n<div style=\"padding:12px\"><h3>Latency</h3><p>p95 180 ms</p></div>\n```"
        val IMAGE_MARKDOWN = "Here is the build chart:\n\n![Build chart](attachments/build-chart.png)"
        val CHIPS = listOf(
            TurnArtifactTarget("art_demoreport", "art_demoreport", "Release readiness report", 3),
            TurnArtifactTarget("art_demoflow", "art_demoflow", "Pairing flow", 1),
        )
        val ATTACHMENTS = listOf(
            MessageAttachmentRef("img-shot", "screenshot.png", "image/png", 48_213),
            MessageAttachmentRef("att-notes", "build-notes.md", "text/markdown", 1_204),
        )
    }
}

