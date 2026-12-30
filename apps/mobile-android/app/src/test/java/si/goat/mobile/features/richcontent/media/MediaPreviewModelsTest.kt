package si.goat.mobile.features.richcontent.media

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class MediaPreviewModelsTest {
    // Compose state written here posts to the main looper once Compose's snapshot observer runs. Run it
    // before Robolectric's reset drops it and leaves Compose's main dispatcher stuck for later classes.
    @org.junit.After
    fun drainMainLooper() {
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(16))
    }

    // --- Markdown image parsing ---

    @Test
    fun parseMarkdownImages_basicAndTitles() {
        val text = """
            ![Screenshot](images/shot.png)
            ![Diagram](https://example.com/a.jpg "System diagram")
            ![Single](a.webp 'Single title')
            ![Paren](b.gif (Paren title))
        """.trimIndent()

        val images = parseMarkdownImages(text)
        assertEquals(
            listOf(
                MarkdownImageRef(source = "images/shot.png", alt = "Screenshot", title = null),
                MarkdownImageRef(
                    source = "https://example.com/a.jpg",
                    alt = "Diagram",
                    title = "System diagram",
                ),
                MarkdownImageRef(source = "a.webp", alt = "Single", title = "Single title"),
                MarkdownImageRef(source = "b.gif", alt = "Paren", title = "Paren title"),
            ),
            images,
        )
    }

    @Test
    fun parseMarkdownImages_angleBracketSrcAndBalancedParens() {
        val text = "![My chart](<charts/Q1 report (final).png> \"Quarterly\") and ![Wiki](https://en.wikipedia.org/wiki/File(1).png)"
        val images = parseMarkdownImages(text)
        assertEquals(
            listOf(
                MarkdownImageRef(
                    source = "charts/Q1 report (final).png",
                    alt = "My chart",
                    title = "Quarterly",
                ),
                MarkdownImageRef(
                    source = "https://en.wikipedia.org/wiki/File(1).png",
                    alt = "Wiki",
                    title = null,
                ),
            ),
            images,
        )
    }

    @Test
    fun parseMarkdownImages_nestedBracketsEscapesEmptyAltAndIgnoresInlineCode() {
        val text = """
            Use `![not an image](ignored.png)` in code, but render ![fig \[1\] [draft]](fig.svg) and ![](empty.png).
        """.trimIndent()
        val images = parseMarkdownImages(text)
        assertEquals(
            listOf(
                MarkdownImageRef(source = "fig.svg", alt = "fig [1] [draft]", title = null),
                MarkdownImageRef(source = "empty.png", alt = "", title = null),
            ),
            images,
        )
    }

    @Test
    fun isSvgImageSource_detectsSvgExtensionsAndDataUris() {
        assertTrue(isSvgImageSource("icon.svg"))
        assertTrue(isSvgImageSource("https://cdn.example.com/logo.SVG?v=2#layer"))
        assertTrue(isSvgImageSource("data:image/svg+xml;base64,PHN2Zz48L3N2Zz4="))
        assertTrue(isSvgImageSource("<diagrams/arch.svg>"))
        assertFalse(isSvgImageSource("photo.png"))
        assertFalse(isSvgImageSource("photo.svg.png"))
        assertFalse(isSvgImageSource("data:image/png;base64,AAAA"))
    }

    @Test
    fun resolveSvgIntrinsicSize_readsWidthHeightOrViewBox() {
        assertEquals(
            MarkdownImageDisplaySize(200f, 100f),
            resolveSvgIntrinsicSize("""<svg width="200px" height="100"></svg>"""),
        )
        assertEquals(
            MarkdownImageDisplaySize(320f, 180f),
            resolveSvgIntrinsicSize("""<svg width="100%" height="100%" viewBox="0 0 320 180"></svg>"""),
        )
        assertNull(resolveSvgIntrinsicSize("""<svg viewBox="0 0 0 100"></svg>"""))
    }

    // --- File kind classification ---

    @Test
    fun isPdfFile_respectsDefiniteMimeAndExtensionFallback() {
        assertTrue(isPdfFile("spec.pdf", "application/pdf"))
        assertTrue(isPdfFile("download", "application/pdf; charset=binary"))
        assertTrue(isPdfFile("spec.PDF?token=1", "application/octet-stream"))
        assertTrue(isPdfFile("spec.pdf", null))
        assertFalse(isPdfFile("spec.pdf", "text/plain"))
        assertFalse(isPdfFile("notes.txt", "application/octet-stream"))
    }

    @Test
    fun classifyAttachmentPreviewKind_detectsAllKindsByMimeAndName() {
        assertEquals(AttachmentPreviewKind.IMAGE, classifyAttachmentPreviewKind("pic.png", "image/png"))
        assertEquals(AttachmentPreviewKind.IMAGE, classifyAttachmentPreviewKind("pic.webp", "application/octet-stream"))
        assertEquals(AttachmentPreviewKind.IMAGE, classifyAttachmentPreviewKind("logo.svg", "image/svg+xml"))
        assertEquals(AttachmentPreviewKind.PDF, classifyAttachmentPreviewKind("doc.pdf", "application/pdf"))
        assertEquals(AttachmentPreviewKind.MARKDOWN, classifyAttachmentPreviewKind("README.md", "text/plain"))
        assertEquals(AttachmentPreviewKind.MARKDOWN, classifyAttachmentPreviewKind("notes", "text/markdown"))
        assertEquals(AttachmentPreviewKind.HTML, classifyAttachmentPreviewKind("page.html", "text/html"))
        assertEquals(AttachmentPreviewKind.TEXT, classifyAttachmentPreviewKind("app.ts", "video/mp2t"))
        assertEquals(AttachmentPreviewKind.TEXT, classifyAttachmentPreviewKind("Dockerfile", ""))
        assertEquals(AttachmentPreviewKind.TEXT, classifyAttachmentPreviewKind("data.json", "application/json"))
        assertEquals(AttachmentPreviewKind.VIDEO, classifyAttachmentPreviewKind("clip.mp4", "video/mp4"))
        assertEquals(AttachmentPreviewKind.AUDIO, classifyAttachmentPreviewKind("voice.m4a", "audio/mp4"))
        assertEquals(AttachmentPreviewKind.ARCHIVE, classifyAttachmentPreviewKind("bundle.zip", "application/zip"))
        assertEquals(AttachmentPreviewKind.SQLITE, classifyAttachmentPreviewKind("app.sqlite3", "application/octet-stream"))
        assertEquals(AttachmentPreviewKind.UNSUPPORTED, classifyAttachmentPreviewKind("blob.bin", "application/octet-stream"))
    }

    @Test
    fun computeSampleSize_usesPowerOfTwoBounds() {
        assertEquals(1, computeSampleSize(800, 600, 2048))
        assertEquals(1, computeSampleSize(2048, 2048, 2048))
        assertEquals(2, computeSampleSize(4096, 2048, 2048))
        assertEquals(4, computeSampleSize(8000, 4000, 2048))
        assertEquals(8, computeSampleSize(9000, 4000, 2048))
        assertEquals(1, computeSampleSize(0, 0, 2048))
    }
}
