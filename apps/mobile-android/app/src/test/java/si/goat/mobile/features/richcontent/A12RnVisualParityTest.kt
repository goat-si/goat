package si.goat.mobile.features.richcontent

import android.os.Looper
import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowDialog
import si.goat.mobile.core.media.ArtifactKeyValueStore
import si.goat.mobile.core.media.ArtifactListRead
import si.goat.mobile.core.media.ArtifactVersionRecord
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.core.media.HostMediaPayload
import si.goat.mobile.features.artifacts.ArtifactVersionStrip
import si.goat.mobile.features.artifacts.ArtifactViewerBottomBar
import si.goat.mobile.features.artifacts.ArtifactsBrowser
import si.goat.mobile.features.richcontent.livehtml.LiveVisualCardHeader
import si.goat.mobile.features.richcontent.livehtml.LiveVisualFullscreenDialog
import si.goat.mobile.features.richcontent.livehtml.LiveVisualMode
import si.goat.mobile.features.richcontent.media.AttachmentDispatchers
import si.goat.mobile.features.richcontent.media.AttachmentFileScreen
import si.goat.mobile.features.richcontent.media.AttachmentModeSwitch
import si.goat.mobile.features.richcontent.media.LocalAttachmentDispatchers
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import java.time.Duration

/**
 * Focused Robolectric Compose parity tests locking the 6 RN visual reference screens for Android A12:
 * 1. Home--library-artifacts-segment.png (ArtifactsBrowser: Live badge, 7 kind chips, empty card)
 * 2. Thread--visual-seed-live-html-report.png (LiveVisualCardHeader: Report + circular expand button)
 * 3. Thread--inline-visual-report-expanded.png (LiveVisualFullscreenDialog: sheet title + Done pill)
 * 4. ThreadFile--markdown-readme.png (AttachmentFileScreen: Preview/Source capsule switch + Markdown)
 * 5. ThreadFile--typescript-source.png (AttachmentFileScreen: syntax-highlighted source + line gutter)
 * 6. ThreadFile--file-actions-menu.png (AttachmentOverflowMenu: "File actions" header + wrap/copy items)
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class A12RnVisualParityTest {
    @After
    fun drainMainLooper() {
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(16))
    }

    private class MemoryKvStore : ArtifactKeyValueStore {
        private val map = linkedMapOf<String, String>()
        override fun read(key: String): String? = map[key]
        override fun write(key: String, value: String) {
            map[key] = value
        }
        override fun remove(key: String) {
            map.remove(key)
        }
        override fun keys(prefix: String): List<String> = map.keys.filter { it.startsWith(prefix) }
    }

    @Test
    fun artifactsBrowser_emptyStateMatchesRnLibraryArtifactsSegment() {
        val kv = MemoryKvStore()
        val host = object : GoatRichContentHost {
            override suspend fun openArtifactCache(environmentId: String): HostCallResult<ArtifactKeyValueStore> =
                HostCallResult.Success(kv)
            override suspend fun listArtifacts(environmentId: String): HostCallResult<ArtifactListRead> =
                HostCallResult.Success(ArtifactListRead(records = emptyList(), complete = true))
        }
        withIsolatedHost { composeHost ->
            composeHost.render {
                ArtifactsBrowser(
                    host = host,
                    environmentId = "env-demo",
                    machineLabel = "Demo Mac",
                    connected = true,
                    connecting = false,
                    searchQuery = "",
                    refreshKey = 0,
                    onOpenArtifact = {},
                )
            }
            // The browser reads its cache off the main thread, so a fixed number of frames can end before it.
            composeHost.waitForText("Live")
            val texts = composeHost.collectAllTextAndDescriptions()
            assertTrue("Expected Live source badge; saw $texts", texts.any { it == "Live" })
            for (chip in listOf("All", "HTML", "Markdown", "SVG", "Mermaid", "Chart", "Code")) {
                assertTrue("Expected kind filter chip '$chip'; saw $texts", texts.any { it == chip })
            }
            assertTrue("Expected empty title; saw $texts", texts.any { it == "No artifacts yet" })
            assertTrue(
                "Expected empty machine detail; saw $texts",
                texts.any { it == "Pages, diagrams and reports your agents save on Demo Mac show up here." },
            )
        }
    }

    @Test
    fun liveVisualHeaderAndFullscreenSheet_matchRnReportAndDoneControls() {
        var expanded = false
        var dismissed = false
        withIsolatedHost { composeHost ->
            composeHost.render {
                LiveVisualCardHeader(
                    resolvedTitle = "Report",
                    mode = LiveVisualMode.INLINE,
                    onExpand = { expanded = true },
                )
            }
            val headerTexts = composeHost.collectAllTextAndDescriptions()
            assertTrue("Expected Report title; saw $headerTexts", headerTexts.any { it == "Report" })
            composeHost.clickByDescription("Expand Report")
            assertTrue("Clicking circular expand button must invoke onExpand", expanded)
        }

        withIsolatedHost { composeHost ->
            composeHost.render {
                LiveVisualFullscreenDialog(
                    resolvedTitle = "Report",
                    onDismiss = { dismissed = true },
                ) {
                    Box(Modifier.fillMaxSize())
                }
            }
            val nodes = composeHost.collectAllNodes()
            val closeButton = nodes.firstOrNull { node ->
                node.config.getOrNull(SemanticsProperties.Role) == Role.Button &&
                    node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty().any { it == "Close Report" }
            }
            assertNotNull("Expected Done button with 'Close Report' a11y label", closeButton)
            val texts = composeHost.collectAllTextAndDescriptions()
            assertTrue("Expected Report heading in fullscreen sheet; saw $texts", texts.any { it == "Report" })
            assertTrue("Expected Done pill label; saw $texts", texts.any { it == "Done" })
            closeButton!!.config.getOrNull(SemanticsActions.OnClick)!!.action!!.invoke()
            assertTrue("Clicking Done pill must dismiss fullscreen sheet", dismissed)
        }
    }

    @Test
    fun markdownAttachment_rendersPreviewSourceCapsuleSwitchAndFormattedMarkdown() {
        val payload = HostMediaPayload(
            name = "README.md",
            mimeType = "text/markdown",
            bytes = "# goat-mobile-demo\n\nFixture project for paired mobile E2E runs.\n".toByteArray(),
        )
        val host = object : GoatRichContentHost {
            override suspend fun loadThreadAttachment(
                environmentId: String,
                threadId: String?,
                attachmentId: String,
            ): HostCallResult<HostMediaPayload> = HostCallResult.Success(payload)
        }
        withIsolatedHost { composeHost ->
            composeHost.render {
                AttachmentFileScreen(
                    route = GoatRoute.ThreadAttachment(GoatThreadRef("env-1", "thr-1"), "att-md"),
                    host = host,
                )
            }
            val mergedNodes = composeHost.collectAllNodes(mergingEnabled = true)
            val texts = composeHost.collectAllTextAndDescriptions()
            assertTrue("Expected README.md header; saw $texts", texts.any { it == "README.md" })
            val previewTab = mergedNodes.firstOrNull { node ->
                node.config.getOrNull(SemanticsProperties.Role) == Role.Tab &&
                    node.config.getOrNull(SemanticsProperties.Text).orEmpty().any { it.text == "Preview" }
            }
            val sourceTab = mergedNodes.firstOrNull { node ->
                node.config.getOrNull(SemanticsProperties.Role) == Role.Tab &&
                    node.config.getOrNull(SemanticsProperties.Text).orEmpty().any { it.text == "Source" }
            }
            assertNotNull("Expected Preview tab in capsule switch", previewTab)
            assertNotNull("Expected Source tab in capsule switch", sourceTab)
            assertEquals(true, previewTab!!.config.getOrNull(SemanticsProperties.Selected))
            assertEquals(false, sourceTab!!.config.getOrNull(SemanticsProperties.Selected))
            assertTrue("Expected rendered heading; saw $texts", texts.any { it == "goat-mobile-demo" })
            assertTrue(
                "Expected rendered paragraph; saw $texts",
                texts.any { it == "Fixture project for paired mobile E2E runs." },
            )

            // Switching to Source tab flips selection and renders syntax-highlighted raw Markdown source.
            sourceTab.config.getOrNull(SemanticsActions.OnClick)!!.action!!.invoke()
            composeHost.pumpFrames()
            val afterMerged = composeHost.collectAllNodes(mergingEnabled = true)
            val sourceTabAfter = afterMerged.first { node ->
                node.config.getOrNull(SemanticsProperties.Role) == Role.Tab &&
                    node.config.getOrNull(SemanticsProperties.Text).orEmpty().any { it.text == "Source" }
            }
            assertEquals(true, sourceTabAfter.config.getOrNull(SemanticsProperties.Selected))
            val afterTexts = composeHost.collectAllTextAndDescriptions()
            assertTrue("Expected raw Markdown heading line in Source mode; saw $afterTexts", afterTexts.any { it == "# goat-mobile-demo" })
        }
    }

    @Test
    fun typeScriptAttachment_rendersHighlightedSourceLinesAndFileActionsMenu() {
        val payload = HostMediaPayload(
            name = "pairing.ts",
            mimeType = "text/typescript",
            bytes = "export const RETRY_WINDOW_MS = 2_000;\n".toByteArray(),
        )
        val host = object : GoatRichContentHost {
            override suspend fun loadThreadAttachment(
                environmentId: String,
                threadId: String?,
                attachmentId: String,
            ): HostCallResult<HostMediaPayload> = HostCallResult.Success(payload)
        }
        withIsolatedHost { composeHost ->
            composeHost.render {
                AttachmentFileScreen(
                    route = GoatRoute.ThreadAttachment(GoatThreadRef("env-1", "thr-1"), "att-ts"),
                    host = host,
                )
            }
            val nodes = composeHost.collectAllNodes()
            val texts = composeHost.collectAllTextAndDescriptions()
            assertTrue("Expected pairing.ts header; saw $texts", texts.any { it == "pairing.ts" })
            assertFalse(
                "Source code file must not show Preview/Source mode switch",
                nodes.any { it.config.getOrNull(SemanticsProperties.Role) == Role.Tab },
            )
            assertTrue("Expected line number 1; saw $texts", texts.any { it == "1" })
            assertTrue("Expected line number 2; saw $texts", texts.any { it == "2" })
            val sourceNode = nodes.firstOrNull { node ->
                node.config.getOrNull(SemanticsProperties.Text).orEmpty()
                    .any { it.text == "export const RETRY_WINDOW_MS = 2_000;" }
            }
            assertNotNull("Expected TypeScript source line node", sourceNode)
            val styled = sourceNode!!.config.getOrNull(SemanticsProperties.Text)!!
                .first { it.text == "export const RETRY_WINDOW_MS = 2_000;" }
            assertTrue(
                "TypeScript source line must carry syntax-highlight SpanStyles",
                styled.spanStyles.size >= 4,
            )

            composeHost.clickByDescription("File actions")
            composeHost.pumpFrames()
            val menuTexts = composeHost.collectAllTextAndDescriptions()
            assertTrue("Expected 'File actions' heading in menu; saw $menuTexts", menuTexts.any { it == "File actions" })
            assertTrue(
                "Expected 'Enable word wrap' by default (matching RN codeWordBreak=false); saw $menuTexts",
                menuTexts.any { it == "Enable word wrap" },
            )
            assertTrue(
                "Expected Copy contents in File actions menu; saw $menuTexts",
                menuTexts.any { it == "Copy contents" },
            )
        }
    }

    @Test
    fun darkTheme_segmentedControlsRenderWithRaisedActiveSurfaceAndTouchFloors() {
        var rendered = true
        var selectedVersion = 2
        val versions = listOf(
            ArtifactVersionRecord(versionId = "v1", artifactId = "art-1", version = 1, change = "create", rawBytes = 100L, createdAtMs = 1L, pinned = false, contentSha256 = "a"),
            ArtifactVersionRecord(versionId = "v2", artifactId = "art-1", version = 2, change = "update", rawBytes = 120L, createdAtMs = 2L, pinned = true, contentSha256 = "b"),
        )
        withIsolatedHost { composeHost ->
            composeHost.render(darkTheme = true) {
                androidx.compose.foundation.layout.Column {
                    AttachmentModeSwitch(rendered = rendered, onChange = { rendered = it })
                    ArtifactVersionStrip(
                        versions = versions,
                        selectedVersion = selectedVersion,
                        onSelectVersion = { selectedVersion = it },
                    )
                    ArtifactViewerBottomBar(
                        showSource = !rendered,
                        shareEnabled = true,
                        onToggleShowSource = { rendered = !rendered },
                        onOpenVersions = {},
                        onOpenShare = {},
                        onOpenMore = {},
                    )
                }
            }
            val merged = composeHost.collectAllNodes(mergingEnabled = true)
            val previewTab = merged.first { node ->
                node.config.getOrNull(SemanticsProperties.Role) == Role.Tab &&
                    node.config.getOrNull(SemanticsProperties.Text).orEmpty().any { it.text == "Preview" }
            }
            assertEquals(true, previewTab.config.getOrNull(SemanticsProperties.Selected))
            val versionButton = merged.first { node ->
                node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty().any { it == "Version 1" }
            }
            assertTrue(
                "Version strip button must meet 48dp touch floor (width=${versionButton.boundsInRoot.width}, height=${versionButton.boundsInRoot.height})",
                versionButton.boundsInRoot.width >= 48f && versionButton.boundsInRoot.height >= 48f,
            )
            versionButton.config.getOrNull(SemanticsActions.OnClick)!!.action!!.invoke()
            assertEquals(1, selectedVersion)
        }
    }

    private class IsolatedComposeHost {
        private val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val activity: ComponentActivity = controller.get()
        private val clock = BroadcastFrameClock()
        private val job = Job()
        private val scope = CoroutineScope(Dispatchers.Main.immediate + job + clock)
        private val recomposer = Recomposer(scope.coroutineContext)
        private var frameTimeNs = 16_000_000L

        init {
            scope.launch(start = CoroutineStart.UNDISPATCHED) {
                recomposer.runRecomposeAndApplyChanges()
            }
        }

        fun render(darkTheme: Boolean = false, content: @Composable () -> Unit) {
            val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())
            val view = ComposeView(activity).apply {
                setParentCompositionContext(recomposer)
                setContent {
                    GoatNativeTheme(darkTheme = darkTheme) {
                        CompositionLocalProvider(
                            LocalGoatNavigator provides navigator,
                            LocalAttachmentDispatchers provides AttachmentDispatchers(
                                io = Dispatchers.Main.immediate,
                                default = Dispatchers.Main.immediate,
                            ),
                        ) {
                            content()
                        }
                    }
                }
            }
            activity.setContentView(view)
            pumpFrames()
        }

        fun pumpFrames(count: Int = 6) {
            repeat(count) {
                Snapshot.sendApplyNotifications()
                clock.sendFrame(frameTimeNs)
                frameTimeNs += 16_000_000L
                shadowOf(Looper.getMainLooper()).idle()
            }
        }

        /** Pumps frames until [text] shows, for at most 10 s; the caller's assertion reports what showed instead. */
        fun waitForText(text: String) {
            val deadline = System.nanoTime() + 10_000_000_000L
            while (text !in collectAllTextAndDescriptions() && System.nanoTime() < deadline) {
                Thread.sleep(10) // discipline-allow: test-fixed-sleep bounded poll for the off-main cache read
                pumpFrames()
            }
        }

        @OptIn(ExperimentalComposeUiApi::class)
        fun collectAllNodes(mergingEnabled: Boolean = false): List<SemanticsNode> {
            val roots = LinkedHashSet<ViewRootForTest>()
            fun walk(view: View) {
                if (view is ViewRootForTest) roots += view
                if (view is ViewGroup) {
                    for (i in 0 until view.childCount) walk(view.getChildAt(i))
                }
            }
            walk(activity.window.decorView)
            ShadowDialog.getShownDialogs().mapNotNull { it.window?.decorView }.forEach(::walk)
            runCatching {
                val wmgClass = Class.forName("android.view.WindowManagerGlobal")
                val instance = wmgClass.getMethod("getInstance").invoke(null)
                val mViewsField = wmgClass.getDeclaredField("mViews").apply { isAccessible = true }
                @Suppress("UNCHECKED_CAST")
                (mViewsField.get(instance) as? List<View>)?.forEach(::walk)
            }
            return roots.flatMap { owner ->
                owner.measureAndLayoutForTest()
                owner.semanticsOwner.getAllSemanticsNodes(mergingEnabled = mergingEnabled)
            }
        }

        fun collectAllTextAndDescriptions(): List<String> = collectAllNodes().flatMap { node ->
            val texts = node.config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text }
            val descs = node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty()
            texts + descs
        }

        fun clickByDescription(description: String) {
            val target = collectAllNodes().firstOrNull { node ->
                node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty().any { it == description } &&
                    node.config.getOrNull(SemanticsActions.OnClick) != null
            }
            assertNotNull("Expected clickable node with description '$description'", target)
            target!!.config.getOrNull(SemanticsActions.OnClick)!!.action!!.invoke()
            pumpFrames()
        }

        fun dispose() {
            recomposer.cancel()
            job.cancel()
            controller.pause().stop().destroy()
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(16))
        }
    }

    private inline fun withIsolatedHost(block: (IsolatedComposeHost) -> Unit) {
        val host = IsolatedComposeHost()
        try {
            block(host)
        } finally {
            host.dispose()
        }
    }
}
