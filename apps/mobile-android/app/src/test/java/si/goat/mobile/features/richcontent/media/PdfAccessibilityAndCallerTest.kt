package si.goat.mobile.features.richcontent.media

import android.graphics.Bitmap
import android.os.Looper
import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.width
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.unit.dp
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.core.media.HostMediaPayload
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import java.time.Duration

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class PdfAccessibilityAndCallerTest {
    // Compose state written here posts to the main looper once Compose's snapshot observer runs. Run it
    // before Robolectric's reset drops it and leaves Compose's main dispatcher stuck for later classes.
    @org.junit.After
    fun drainMainLooper() {
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(16))
    }


    // ---- Finding 3: Caller boundary (HostMediaPayload.sourceUrl -> PdfPreviewArgs) ----

    @Test
    fun buildPdfPreviewArgs_forwardsPayloadSourceUrlAndInitialPageForRelativeLinks() {
        val bytes = "%PDF-1.4\n%%EOF\n".toByteArray()
        val payload = HostMediaPayload(
            name = "spec.pdf",
            mimeType = "application/pdf",
            bytes = bytes,
            sourceUrl = "https://host.test/api/assets/tok/files/spec.pdf#page=4",
        )

        val args = buildPdfPreviewArgs(payload)
        assertEquals("https://host.test/api/assets/tok/files/spec.pdf#page=4", args.sourceUri)
        assertEquals(4, args.initialPage)
        assertTrue(args.bytes.contentEquals(bytes))
        assertEquals(
            "https://host.test/api/assets/tok/other.pdf#page=2",
            pdfLinkUrl("../other.pdf#page=2", args.sourceUri),
        )
    }

    @Test
    fun buildPdfPreviewArgs_handlesMissingOrBlankSourceUrlAndOptionalFallback() {
        val bytes = "%PDF-1.4\n".toByteArray()
        // 3-arg constructor keeps default sourceUrl = null for backwards compatibility.
        val withoutSource = HostMediaPayload("doc.pdf", "application/pdf", bytes)
        assertNull(withoutSource.sourceUrl)

        val defaultArgs = buildPdfPreviewArgs(withoutSource)
        assertNull(defaultArgs.sourceUri)
        assertEquals(1, defaultArgs.initialPage)

        val blankPayload = HostMediaPayload("doc.pdf", "application/pdf", bytes, sourceUrl = "   ")
        val fallbackArgs = buildPdfPreviewArgs(
            payload = blankPayload,
            fallbackSourceUri = "https://host.test/doc.pdf#page=3",
        )
        assertEquals("https://host.test/doc.pdf#page=3", fallbackArgs.sourceUri)
        assertEquals(3, fallbackArgs.initialPage)

        // Overlay rect projection mirrors ContentScale.Fit (pillarboxed 100x1000 in 1000x4000 -> offsetLeft=300, scale=4).
        val mapped = mapPdfPageRectToContainerPx(
            rect = PdfPageRect(left = 10f, top = 250f, right = 60f, bottom = 300f),
            containerWidthPx = 1000f,
            containerHeightPx = 4000f,
            pageWidthPt = 100,
            pageHeightPt = 1000,
        )
        assertNotNull(mapped)
        assertEquals(340f, mapped!!.left, 0.01f)
        assertEquals(1000f, mapped.top, 0.01f)
        assertEquals(540f, mapped.right, 0.01f)
        assertEquals(1200f, mapped.bottom, 0.01f)
    }

    // ---- Finding 2: Accessible TalkBack semantics for PDF page links ----

    @OptIn(ExperimentalComposeUiApi::class)
    @Test
    fun pdfPageContent_exposesAccessibleLinkNodesAndActivatesInjectedUrlOpener() {
        val openedUrls = mutableListOf<String>()
        val bitmap = Bitmap.createBitmap(100, 140, Bitmap.Config.ARGB_8888).asImageBitmap()
        val links = listOf(
            PdfPageLink(
                uri = "https://example.com/docs/intro",
                bounds = listOf(PdfPageRect(left = 50f, top = 80f, right = 300f, bottom = 120f)),
            ),
            PdfPageLink(
                uri = "../sibling.pdf#page=2",
                bounds = listOf(PdfPageRect(left = 50f, top = 200f, right = 300f, bottom = 240f)),
            ),
            PdfPageLink(
                uri = "javascript:alert(1)",
                bounds = listOf(PdfPageRect(left = 50f, top = 300f, right = 300f, bottom = 340f)),
            ),
        )

        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            val activity = controller.get()
            activity.setContent {
                GoatNativeTheme(darkTheme = false) {
                    Box(modifier = Modifier.width(360.dp)) {
                        PdfPageContent(
                            pageBitmap = bitmap,
                            pageNumber = 1,
                            totalPages = 2,
                            pageWidthPt = 600,
                            pageHeightPt = 800,
                            displayAspectRatio = 0.75f,
                            links = links,
                            sourceUri = "https://host.test/api/assets/files/a.pdf",
                            onToggleZoom = {},
                            onOpenUrl = { url ->
                                openedUrls += url
                                true
                            },
                        )
                    }
                }
            }

            val nodes = collectSemanticsNodes(activity.window.decorView)

            val absoluteLinkNode = findLinkNode(nodes, "example.com/docs/intro")
            assertNotNull("Expected accessible semantics node for absolute link", absoluteLinkNode)
            assertEquals(Role.Button, absoluteLinkNode!!.config.getOrNull(SemanticsProperties.Role))
            val absoluteClick = absoluteLinkNode.config.getOrNull(SemanticsActions.OnClick)?.action
            assertNotNull("Absolute link node must expose OnClick action", absoluteClick)
            assertTrue(absoluteClick!!.invoke())

            val relativeLinkNode = findLinkNode(nodes, "host.test/api/assets/sibling.pdf")
            assertNotNull("Expected accessible semantics node for resolved relative link", relativeLinkNode)
            assertEquals(Role.Button, relativeLinkNode!!.config.getOrNull(SemanticsProperties.Role))
            val relativeClick = relativeLinkNode.config.getOrNull(SemanticsActions.OnClick)?.action
            assertNotNull("Relative link node must expose OnClick action", relativeClick)
            assertTrue(relativeClick!!.invoke())

            // Unsafe javascript: link must NOT be exposed as an accessible TalkBack node.
            assertFalse(
                "Unsafe javascript: link must not appear in semantics tree",
                nodes.any { node ->
                    node.config.getOrNull(SemanticsProperties.ContentDescription)
                        .orEmpty()
                        .any { desc -> desc.contains("javascript", ignoreCase = true) }
                },
            )

            assertEquals(
                listOf(
                    "https://example.com/docs/intro",
                    "https://host.test/api/assets/sibling.pdf#page=2",
                ),
                openedUrls,
            )
        } finally {
            controller.pause().stop().destroy()
        }
    }

    @OptIn(ExperimentalComposeUiApi::class)
    @Test
    fun pdfPageContent_omitsRelativeLinkNodeWhenSourceUriIsAbsent() {
        val bitmap = Bitmap.createBitmap(100, 140, Bitmap.Config.ARGB_8888).asImageBitmap()
        val links = listOf(
            PdfPageLink(
                uri = "../only-relative.pdf",
                bounds = listOf(PdfPageRect(left = 20f, top = 20f, right = 200f, bottom = 60f)),
            ),
        )

        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            val activity = controller.get()
            activity.setContent {
                GoatNativeTheme(darkTheme = false) {
                    Box(modifier = Modifier.width(360.dp)) {
                        PdfPageContent(
                            pageBitmap = bitmap,
                            pageNumber = 1,
                            totalPages = 1,
                            pageWidthPt = 600,
                            pageHeightPt = 800,
                            displayAspectRatio = 0.75f,
                            links = links,
                            sourceUri = null,
                            onToggleZoom = {},
                            onOpenUrl = { true },
                        )
                    }
                }
            }

            val nodes = collectSemanticsNodes(activity.window.decorView)
            assertFalse(
                "Unresolvable relative link must not expose a dead TalkBack button",
                nodes.any { node ->
                    node.config.getOrNull(SemanticsProperties.Role) == Role.Button &&
                        node.config.getOrNull(SemanticsProperties.ContentDescription)
                            .orEmpty()
                            .any { it.contains("only-relative", ignoreCase = true) }
                },
            )
        } finally {
            controller.pause().stop().destroy()
        }
    }

    @OptIn(ExperimentalComposeUiApi::class)
    private fun collectSemanticsNodes(root: View): List<SemanticsNode> {
        val looper = shadowOf(Looper.getMainLooper())
        repeat(4) { looper.idleFor(Duration.ofMillis(16)) }
        looper.idle()
        return findComposeRoots(root).flatMap { owner ->
            owner.measureAndLayoutForTest()
            owner.semanticsOwner.getAllSemanticsNodes(mergingEnabled = true)
        }
    }

    private fun findComposeRoots(view: View): List<ViewRootForTest> = when (view) {
        is ViewRootForTest -> listOf(view)
        is ViewGroup -> (0 until view.childCount).flatMap { findComposeRoots(view.getChildAt(it)) }
        else -> emptyList()
    }

    private fun findLinkNode(nodes: List<SemanticsNode>, expectedTargetSubstring: String): SemanticsNode? =
        nodes.firstOrNull { node ->
            node.config.getOrNull(SemanticsProperties.ContentDescription)
                .orEmpty()
                .any { desc -> desc.contains(expectedTargetSubstring) }
        }
}
