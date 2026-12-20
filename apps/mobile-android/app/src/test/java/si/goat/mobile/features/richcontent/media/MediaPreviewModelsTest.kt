package si.goat.mobile.features.richcontent.media

import android.content.Context
import androidx.test.core.app.ApplicationProvider
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.R
import si.goat.mobile.core.media.MessageAttachmentRef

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
    fun standaloneVsInlineMarkdownImageDetection() {
        assertTrue(isStandaloneMarkdownImage("![hero](hero.png)"))
        assertTrue(isStandaloneMarkdownImage("  ![hero](hero.png \"title\")  "))
        assertTrue(isStandaloneMarkdownImage("![a](a.png)\n![b](b.png)"))
        assertFalse(isStandaloneMarkdownImage("Here is ![hero](hero.png)"))
        assertFalse(isStandaloneMarkdownImage("![hero](hero.png) caption text"))
        assertFalse(isStandaloneMarkdownImage("Just plain text"))
        assertFalse(isStandaloneMarkdownImage("   "))
    }

    @Test
    fun resolveMarkdownImageDisplaySize_respectsMaxBoundsAndNoUpscale() {
        // Large landscape image bounded by availableWidth (320)
        val wide = resolveMarkdownImageDisplaySize(1600f, 800f, availableWidth = 320f)
        assertEquals(MarkdownImageDisplaySize(320f, 160f), wide)

        // Large portrait image bounded by MARKDOWN_IMAGE_MAX_HEIGHT (480)
        val tall = resolveMarkdownImageDisplaySize(600f, 1200f, availableWidth = 600f)
        assertEquals(MarkdownImageDisplaySize(240f, 480f), tall)

        // Large square image on wide screen bounded by MARKDOWN_IMAGE_MAX_WIDTH (480)
        val square = resolveMarkdownImageDisplaySize(1000f, 1000f, availableWidth = 700f)
        assertEquals(MarkdownImageDisplaySize(480f, 480f), square)

        // Small icon is never upscaled beyond 1x
        val small = resolveMarkdownImageDisplaySize(64f, 48f, availableWidth = 360f)
        assertEquals(MarkdownImageDisplaySize(64f, 48f), small)

        // Invalid dimensions return null
        assertNull(resolveMarkdownImageDisplaySize(0f, 100f, 320f))
        assertNull(resolveMarkdownImageDisplaySize(100f, -1f, 320f))
        assertNull(resolveMarkdownImageDisplaySize(Float.NaN, 100f, 320f))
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

    // --- File type label & attachment size ---

    @Test
    fun attachmentFileTypeLabel_matchesRnRules() {
        val resources = ApplicationProvider.getApplicationContext<Context>().resources
        assertEquals("PDF", attachmentFileTypeLabel("report.pdf", "application/pdf", resources))
        assertEquals("PDF", attachmentFileTypeLabel("document", "application/pdf", resources))
        assertEquals("PDF", attachmentFileTypeLabel("report.PDF", "application/octet-stream", resources))
        assertEquals("JSON", attachmentFileTypeLabel("config.json", "application/json", resources))
        assertEquals("CSV", attachmentFileTypeLabel("metrics.csv", "text/csv", resources))
        assertEquals("MARKDOWN", attachmentFileTypeLabel("notes.markdown", "text/markdown", resources))
        assertEquals("File", attachmentFileTypeLabel("Makefile", "text/plain", resources))
        assertEquals("File", attachmentFileTypeLabel("archive.verylongext", "application/octet-stream", resources))
    }

    @Test
    fun formatAttachmentSize_matchesRnRoundingBoundary() {
        assertEquals("0 bytes", formatAttachmentSize(0L))
        assertEquals("0 bytes", formatAttachmentSize(-5L))
        assertEquals("1 KB", formatAttachmentSize(1L))
        assertEquals("1 KB", formatAttachmentSize(1024L))
        assertEquals("2 KB", formatAttachmentSize(1025L))
        assertEquals("1023 KB", formatAttachmentSize(1023L * 1024L))
        // 1023.5 KB rounds up to 1024 KB, which switches to MB so it reads "1.0 MB" not "1024 KB"
        assertEquals("1.0 MB", formatAttachmentSize(1023L * 1024L + 512L))
        assertEquals("1.0 MB", formatAttachmentSize(1024L * 1024L))
        assertEquals("2.5 MB", formatAttachmentSize((2.5 * 1024 * 1024).toLong()))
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
    fun imageVideoAudioAndUnknownAttachmentHelpers() {
        assertTrue(isImageAttachment("photo.jpg", "image/jpeg"))
        assertTrue(isImageAttachment("photo.png", "application/octet-stream"))
        assertFalse(isImageAttachment("vector.svg", "image/svg+xml"))
        assertFalse(isImageAttachment("fake.png", "text/plain"))

        assertTrue(isVideoAttachment("demo.mp4", "video/mp4"))
        assertFalse(isVideoAttachment("index.ts", "video/mp2t"))

        assertEquals("audio", inlineFilePreviewKind("clip.mp3", "audio/mpeg"))
        assertNull(inlineFilePreviewKind("doc.pdf", "application/pdf"))

        assertTrue(isUnknownAttachment(MessageAttachmentRef("", "mystery", "", 0L)))
        assertTrue(isUnknownAttachment(MessageAttachmentRef("att-1", "mystery", "unknown", 10L)))
        assertTrue(isUnknownAttachment(MessageAttachmentRef("att-1", "mystery", "text/plain", -1L)))
        assertFalse(isUnknownAttachment(MessageAttachmentRef("att-1", "notes.txt", "text/plain", 42L)))
    }

    @Test
    fun resolveAttachmentPresentation_matchesRnModes() {
        assertEquals(
            AttachmentRenderedMode.TABLE to AttachmentActiveMode.TABLE,
            resolveAttachmentPresentation(AttachmentPreviewKind.TEXT, hasTable = true, rendered = true),
        )
        assertEquals(
            AttachmentRenderedMode.TABLE to AttachmentActiveMode.SOURCE,
            resolveAttachmentPresentation(AttachmentPreviewKind.TEXT, hasTable = true, rendered = false),
        )
        assertEquals(
            AttachmentRenderedMode.MARKDOWN to AttachmentActiveMode.MARKDOWN,
            resolveAttachmentPresentation(AttachmentPreviewKind.MARKDOWN, hasTable = false, rendered = true),
        )
        assertEquals(
            AttachmentRenderedMode.HTML to AttachmentActiveMode.SOURCE,
            resolveAttachmentPresentation(AttachmentPreviewKind.HTML, hasTable = false, rendered = false),
        )
        assertEquals(
            null to AttachmentActiveMode.SOURCE,
            resolveAttachmentPresentation(AttachmentPreviewKind.TEXT, hasTable = false, rendered = true),
        )
    }

    // --- Collage layout & gallery index math ---

    @Test
    fun collageLayoutAndGridPartitioning() {
        assertEquals(CollageLayoutMode.SINGLE, resolveCollageLayoutMode(1))
        assertEquals(CollageLayoutMode.PAIR, resolveCollageLayoutMode(2))
        assertEquals(CollageLayoutMode.TRIPLE, resolveCollageLayoutMode(3))
        assertEquals(CollageLayoutMode.GRID, resolveCollageLayoutMode(4))
        assertEquals(CollageLayoutMode.GRID, resolveCollageLayoutMode(7))

        assertEquals(
            listOf(listOf("a", "b"), listOf("c", "d"), listOf("e")),
            partitionCollageGridRows(listOf("a", "b", "c", "d", "e")),
        )

        assertEquals(4f / 3f, clampImageAspectRatio(null), 0.0001f)
        assertEquals(4f / 3f, clampImageAspectRatio(0f), 0.0001f)
        assertEquals(0.6f, clampImageAspectRatio(0.2f), 0.0001f)
        assertEquals(2.0f, clampImageAspectRatio(4.0f), 0.0001f)
        assertEquals(1.5f, clampImageAspectRatio(1.5f), 0.0001f)
    }

    @Test
    fun galleryIndexMath_deduplicatesAndFindsSelectedIndex() {
        val a = MarkdownImageRef("a.png", "A", null)
        val b = MarkdownImageRef("b.png", "B", null)
        val bUpdated = MarkdownImageRef("b.png", "B latest", null)
        val c = MarkdownImageRef("c.png", "C", null)

        val (items, index) = buildDeduplicatedGallery(
            selected = bUpdated,
            gallery = listOf(a, b, a, c),
            keyOf = { it.source },
        )
        assertEquals(listOf(a, bUpdated, c), items)
        assertEquals(1, index)

        // When selected is missing from gallery, it is inserted at index 0
        val missing = MarkdownImageRef("z.png", "Z", null)
        val (prepended, prependedIndex) = buildDeduplicatedGallery(
            selected = missing,
            gallery = listOf(a, b),
            keyOf = { it.source },
        )
        assertEquals(listOf(missing, a, b), prepended)
        assertEquals(0, prependedIndex)

        assertEquals(0, clampGalleryIndex(-1, 3))
        assertEquals(2, clampGalleryIndex(9, 3))
        assertEquals(0, clampGalleryIndex(0, 0))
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

    @Test
    fun markdownImageFallbackLabel_prefersAltThenTitleThenFileName() {
        val defaultLabel = ApplicationProvider.getApplicationContext<Context>().getString(R.string.media_studio_kind_image)
        assertEquals("Hero", markdownImageFallbackLabel(MarkdownImageRef("a/b.png", "Hero", "Title"), defaultLabel))
        assertEquals("Title", markdownImageFallbackLabel(MarkdownImageRef("a/b.png", "  ", "Title"), defaultLabel))
        assertEquals("b.png", markdownImageFallbackLabel(MarkdownImageRef("a/b.png?v=1", "", null), defaultLabel))
        assertEquals("Image", markdownImageFallbackLabel(MarkdownImageRef("", "", null), defaultLabel))
    }
}
