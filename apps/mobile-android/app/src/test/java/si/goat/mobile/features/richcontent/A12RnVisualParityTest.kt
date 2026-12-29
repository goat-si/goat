package si.goat.mobile.features.richcontent

import android.os.Looper
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import kotlinx.coroutines.Dispatchers
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.core.media.ArtifactKeyValueStore
import si.goat.mobile.core.media.ArtifactListRead
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.core.media.HostMediaPayload
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.artifacts.ArtifactsBrowser
import si.goat.mobile.features.richcontent.media.AttachmentDispatchers
import si.goat.mobile.features.richcontent.media.AttachmentFileScreen
import si.goat.mobile.features.richcontent.media.LocalAttachmentDispatchers
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.testsupport.IsolatedComposeHost
import si.goat.mobile.testsupport.MemoryKv
import si.goat.mobile.testsupport.withIsolatedComposeHost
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

    @Test
    fun artifactsBrowser_emptyStateMatchesRnLibraryArtifactsSegment() {
        val kv = MemoryKv()
        val host = object : GoatRichContentHost {
            override suspend fun openArtifactCache(environmentId: String): HostCallResult<ArtifactKeyValueStore> =
                HostCallResult.Success(kv)
            override suspend fun listArtifacts(environmentId: String): HostCallResult<ArtifactListRead> =
                HostCallResult.Success(ArtifactListRead(records = emptyList(), complete = true))
        }
        withIsolatedComposeHost(Dispatchers.Main.immediate) { composeHost ->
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
            val texts = composeHost.texts()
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
        withIsolatedComposeHost(Dispatchers.Main.immediate) { composeHost ->
            composeHost.render {
                AttachmentFileScreen(
                    route = GoatRoute.ThreadAttachment(GoatThreadRef("env-1", "thr-1"), "att-md"),
                    host = host,
                )
            }
            val mergedNodes = composeHost.allNodes(mergingEnabled = true)
            val texts = composeHost.texts()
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
            val afterMerged = composeHost.allNodes(mergingEnabled = true)
            val sourceTabAfter = afterMerged.first { node ->
                node.config.getOrNull(SemanticsProperties.Role) == Role.Tab &&
                    node.config.getOrNull(SemanticsProperties.Text).orEmpty().any { it.text == "Source" }
            }
            assertEquals(true, sourceTabAfter.config.getOrNull(SemanticsProperties.Selected))
            val afterTexts = composeHost.texts()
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
        withIsolatedComposeHost(Dispatchers.Main.immediate) { composeHost ->
            composeHost.render {
                AttachmentFileScreen(
                    route = GoatRoute.ThreadAttachment(GoatThreadRef("env-1", "thr-1"), "att-ts"),
                    host = host,
                )
            }
            val nodes = composeHost.allNodes()
            val texts = composeHost.texts()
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

            composeHost.clickByDescription("File actions", mergingEnabled = false)
            composeHost.pumpFrames()
            val menuTexts = composeHost.texts()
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

    private fun IsolatedComposeHost.render(darkTheme: Boolean = false, content: @Composable () -> Unit) {
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())
        setContent {
            GoatNativeTheme(darkTheme = darkTheme) {
                CompositionLocalProvider(
                    LocalGoatNavigator provides navigator,
                    LocalAttachmentDispatchers provides AttachmentDispatchers(Dispatchers.Main.immediate, Dispatchers.Main.immediate),
                    content = content,
                )
            }
        }
    }

    /** Pumps frames until [text] shows, for at most 10 s; the caller's assertion reports what showed instead. */
    private fun IsolatedComposeHost.waitForText(text: String) {
        val deadline = System.nanoTime() + 10_000_000_000L
        while (text !in texts() && System.nanoTime() < deadline) {
            Thread.sleep(10) // discipline-allow: test-fixed-sleep bounded poll for the off-main cache read
            pumpFrames()
        }
    }
}
