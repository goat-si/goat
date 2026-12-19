package si.goat.mobile.features.richcontent.media

import android.graphics.Bitmap
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.async
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.IOException
import java.util.concurrent.atomic.AtomicInteger

@OptIn(ExperimentalCoroutinesApi::class)
class PdfPreviewLogicTest {

    // ---- Finding 1: Page render dimension math ----

    @Test
    fun computePdfPageRenderDimensions_standardLetterPage_scalesUpToMaxScaleWithinCaps() {
        val dims = computePdfPageRenderDimensions(
            pageWidthPt = 612,
            pageHeightPt = 792,
            maxWidthPx = 2160,
            maxHeightPx = 2160,
        )
        assertEquals(1224, dims.widthPx)
        assertEquals(1584, dims.heightPx)
        assertTrue(dims.widthPx.toLong() * dims.heightPx.toLong() <= PDF_RENDER_MAX_PIXELS)
        assertEquals(612f / 792f, dims.aspectRatio, 0.001f)
    }

    @Test
    fun computePdfPageRenderDimensions_hugePage_respectsSideCapsAndPixelBudgetWithoutOom() {
        val dims = computePdfPageRenderDimensions(
            pageWidthPt = 20_000,
            pageHeightPt = 20_000,
            maxWidthPx = 2160,
            maxHeightPx = 2160,
            maxPixels = PDF_RENDER_MAX_PIXELS,
        )
        assertTrue("widthPx=${dims.widthPx} must be <= 2160", dims.widthPx <= 2160)
        assertTrue("heightPx=${dims.heightPx} must be <= 2160", dims.heightPx <= 2160)
        val totalPixels = dims.widthPx.toLong() * dims.heightPx.toLong()
        assertTrue(
            "totalPixels=$totalPixels must be <= $PDF_RENDER_MAX_PIXELS",
            totalPixels <= PDF_RENDER_MAX_PIXELS,
        )
        assertEquals(dims.widthPx, dims.heightPx)
        assertTrue("scale should drop below 0.5f when needed", dims.widthPx < 10_000)
    }

    @Test
    fun computePdfPageRenderDimensions_tinyPage_neverExceedsMaxScaleAndStaysPositive() {
        val dims = computePdfPageRenderDimensions(
            pageWidthPt = 10,
            pageHeightPt = 12,
            maxWidthPx = 1440,
            maxHeightPx = 2880,
        )
        assertEquals(20, dims.widthPx)
        assertEquals(24, dims.heightPx)

        val zeroDims = computePdfPageRenderDimensions(
            pageWidthPt = 0,
            pageHeightPt = -5,
            maxWidthPx = 1440,
            maxHeightPx = 2880,
        )
        assertEquals(2, zeroDims.widthPx)
        assertEquals(2, zeroDims.heightPx)
    }

    @Test
    fun computePdfPageRenderDimensions_extremeAspectRatios_clampedWithinCapsAndPixelBudget() {
        val ultraWide = computePdfPageRenderDimensions(
            pageWidthPt = 100_000,
            pageHeightPt = 5,
            maxWidthPx = 1440,
            maxHeightPx = 2880,
            maxPixels = PDF_RENDER_MAX_PIXELS,
        )
        assertEquals(1440, ultraWide.widthPx)
        assertEquals(1, ultraWide.heightPx)
        assertTrue(ultraWide.widthPx.toLong() * ultraWide.heightPx.toLong() <= PDF_RENDER_MAX_PIXELS)

        val ultraTall = computePdfPageRenderDimensions(
            pageWidthPt = 5,
            pageHeightPt = 100_000,
            maxWidthPx = 1440,
            maxHeightPx = 2880,
            maxPixels = PDF_RENDER_MAX_PIXELS,
        )
        assertEquals(1, ultraTall.widthPx)
        assertEquals(2880, ultraTall.heightPx)
        assertTrue(ultraTall.widthPx.toLong() * ultraTall.heightPx.toLong() <= PDF_RENDER_MAX_PIXELS)

        // Tight pixel budget smaller than side cap still obeys pixel budget even when short side clamps to 1
        val tightBudget = computePdfPageRenderDimensions(
            pageWidthPt = 1,
            pageHeightPt = 100_000,
            maxWidthPx = 1440,
            maxHeightPx = 2880,
            maxPixels = 1000,
        )
        assertEquals(1, tightBudget.widthPx)
        assertEquals(1000, tightBudget.heightPx)
        assertTrue(tightBudget.widthPx.toLong() * tightBudget.heightPx.toLong() <= 1000L)
    }

    // ---- Finding 4: pdfInitialPage & pdfInitialPageIndex ----

    @Test
    fun pdfInitialPage_parsesPositiveIntegerFragmentAndFallsBackToOne() {
        assertEquals(1, pdfInitialPage("https://example.com/doc.pdf"))
        assertEquals(3, pdfInitialPage("https://example.com/doc.pdf#page=3"))
        assertEquals(5, pdfInitialPage("https://example.com/doc.pdf#zoom=100&page=5&view=FitH"))
        assertEquals(2, pdfInitialPage("https://example.com/doc.pdf#page=2#ignored"))
        assertEquals(4, pdfInitialPage("file:///draft.pdf#page=%34"))
        assertEquals(1, pdfInitialPage("https://example.com/doc.pdf#page=0"))
        assertEquals(1, pdfInitialPage("https://example.com/doc.pdf#page=-2"))
        assertEquals(1, pdfInitialPage("https://example.com/doc.pdf#page=2.5"))
        assertEquals(1, pdfInitialPage("https://example.com/doc.pdf#page=abc"))
        assertEquals(1, pdfInitialPage("https://example.com/doc.pdf#page="))
        assertEquals(1, pdfInitialPage("https://example.com/doc.pdf#"))
        assertEquals(1, pdfInitialPage(""))
    }

    @Test
    fun pdfInitialPageIndex_clampsToZeroBasedPageBounds() {
        assertEquals(0, pdfInitialPageIndex(initialPage = 1, pageCount = 5))
        assertEquals(2, pdfInitialPageIndex(initialPage = 3, pageCount = 5))
        assertEquals(4, pdfInitialPageIndex(initialPage = 99, pageCount = 5))
        assertEquals(0, pdfInitialPageIndex(initialPage = 0, pageCount = 5))
        assertEquals(0, pdfInitialPageIndex(initialPage = -3, pageCount = 5))
        assertEquals(0, pdfInitialPageIndex(initialPage = 2, pageCount = 0))
    }

    // ---- Finding 4: pdfLinkUrl ----

    @Test
    fun pdfLinkUrl_resolvesRelativeAndAbsoluteHttpLinksLikeRn() {
        assertEquals(
            "https://environment.test/api/assets/token/next.pdf#page=2",
            pdfLinkUrl("../next.pdf#page=2", "https://environment.test/api/assets/token/files/a.pdf"),
        )
        assertEquals(
            "https://example.com/?q=one#section",
            pdfLinkUrl("https://example.com/?q=one#section", "file:///cache/preview.pdf"),
        )
        assertEquals(
            "http://example.com/path",
            pdfLinkUrl("http://example.com/path", null),
        )
        assertEquals(
            "https://example.com/Path",
            pdfLinkUrl("HTTPS://example.com/Path", null),
        )
        assertNull(pdfLinkUrl("../relative.pdf", null))
    }

    @Test
    fun pdfLinkUrl_rejectsUnsafeInvalidOrCredentialedUrls() {
        val rejected = listOf(
            "",
            "   ",
            "javascript:alert(1)",
            "data:text/html,hello",
            "file:///private/a.pdf",
            "intent://open",
            "tel:+15551234567",
            "https://[",
            "https://user:pass@example.com/secret",
            "https://example.com/line\nbreak",
            "http:opaque-no-slashes",
            "https:///missing-host",
        )
        for (href in rejected) {
            assertNull("Expected null for href=$href", pdfLinkUrl(href, "https://environment.test/a.pdf"))
        }
    }

    // ---- Finding 4: Tap coordinate mapping & link hit testing ----

    @Test
    fun mapTapToPdfPagePointAndFindLink_mapsExactAndLetterboxedCoordinates() {
        // Exact fit: 600x800 page in 1200x1600 container (scale 2.0)
        val center = mapTapToPdfPagePoint(
            tapX = 600f,
            tapY = 800f,
            containerWidthPx = 1200f,
            containerHeightPx = 1600f,
            pageWidthPt = 600,
            pageHeightPt = 800,
        )
        assertNotNull(center)
        assertEquals(300f, center!!.x, 0.01f)
        assertEquals(400f, center.y, 0.01f)

        // Pillarbox: 100x1000 page in 1000x4000 container (scale 4.0, renderedW=400, offsetLeft=300)
        val inMargin = mapTapToPdfPagePoint(
            tapX = 100f,
            tapY = 500f,
            containerWidthPx = 1000f,
            containerHeightPx = 4000f,
            pageWidthPt = 100,
            pageHeightPt = 1000,
        )
        assertNull(inMargin)

        val insidePillarbox = mapTapToPdfPagePoint(
            tapX = 500f,
            tapY = 2000f,
            containerWidthPx = 1000f,
            containerHeightPx = 4000f,
            pageWidthPt = 100,
            pageHeightPt = 1000,
        )
        assertNotNull(insidePillarbox)
        assertEquals(50f, insidePillarbox!!.x, 0.01f)
        assertEquals(500f, insidePillarbox.y, 0.01f)

        val link = PdfPageLink(
            uri = "https://example.com/docs",
            bounds = listOf(PdfPageRect(left = 20f, top = 480f, right = 80f, bottom = 520f)),
        )
        assertEquals(link, findPdfLinkAtPoint(insidePillarbox, listOf(link)))
        assertNull(findPdfLinkAtPoint(PdfPagePoint(5f, 500f), listOf(link)))
    }

    // ---- Finding 4: Zoom & pan math ----

    @Test
    fun pdfZoomAndPanMath_togglesClampsAndReleasesVerticalScrollAtEdge() {
        assertEquals(PDF_DOUBLE_TAP_ZOOM, togglePdfZoom(PDF_MIN_ZOOM), 0.001f)
        assertEquals(PDF_MIN_ZOOM, togglePdfZoom(PDF_DOUBLE_TAP_ZOOM), 0.001f)
        assertEquals(PDF_MAX_ZOOM, clampPdfZoom(10f), 0.001f)
        assertEquals(PDF_MIN_ZOOM, clampPdfZoom(0.2f), 0.001f)

        // Viewport 1000x1000 at 2.5x -> maxX = 750, maxY = 750
        val insideBounds = applyPdfPanDelta(
            currentOffsetX = 0f,
            currentOffsetY = 0f,
            deltaX = 50f,
            deltaY = -100f,
            scale = 2.5f,
            viewportWidthPx = 1000f,
            viewportHeightPx = 1000f,
        )
        assertEquals(50f, insideBounds.offsetX, 0.01f)
        assertEquals(-100f, insideBounds.offsetY, 0.01f)
        assertTrue(insideBounds.shouldConsumeGesture)

        // Already at bottom pan edge (-750), dragging further up (negative deltaY) with tiny X wobble:
        // must NOT consume so LazyColumn keeps scrolling vertically.
        val atBottomEdge = applyPdfPanDelta(
            currentOffsetX = 0f,
            currentOffsetY = -750f,
            deltaX = 2f,
            deltaY = -40f,
            scale = 2.5f,
            viewportWidthPx = 1000f,
            viewportHeightPx = 1000f,
        )
        assertFalse(atBottomEdge.shouldConsumeGesture)
        assertEquals(0f, atBottomEdge.offsetX, 0.01f)
        assertEquals(-750f, atBottomEdge.offsetY, 0.01f)
    }

    // ---- Findings 2 & 3: Structured lifecycle cleanup & mutex-serialized close ----

    private class FakeTempFile(
        private val onWrite: (ByteArray) -> Unit = {},
    ) : PdfTempFile {
        val deleteCount = AtomicInteger(0)
        override fun writeBytes(bytes: ByteArray) = onWrite(bytes)
        override fun delete() {
            deleteCount.incrementAndGet()
        }
    }

    private class FakeDescriptor : PdfDescriptor {
        val closeCount = AtomicInteger(0)
        override fun close() {
            closeCount.incrementAndGet()
        }
    }

    private class FakePage(
        private val engine: FakeEngine,
        override val width: Int = 612,
        override val height: Int = 792,
    ) : PdfPageResource {
        val closeCount = AtomicInteger(0)
        override fun renderToBitmap(bitmap: Bitmap) = Unit
        override fun extractLinks(): List<PdfPageLink> = emptyList()
        override fun close() {
            if (closeCount.incrementAndGet() == 1) {
                engine.openPages.decrementAndGet()
            }
        }
    }

    private class FakeEngine(
        override val pageCount: Int = 2,
    ) : PdfEngine {
        val openPages = AtomicInteger(0)
        val closeCount = AtomicInteger(0)
        @Volatile
        var closedWhilePageOpen: Boolean = false

        override fun openPage(index: Int): PdfPageResource {
            check(closeCount.get() == 0) { "Engine already closed" }
            openPages.incrementAndGet()
            return FakePage(this)
        }

        override fun close() {
            if (openPages.get() > 0) {
                closedWhilePageOpen = true
                throw IllegalStateException("Cannot close renderer while a page is open")
            }
            closeCount.incrementAndGet()
        }
    }

    @Test
    fun sessionHolder_cleansUpExactlyOnce_onWriteFailure() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val tempFile = FakeTempFile(onWrite = { throw IOException("disk full") })
        var descriptorOpened = false
        val holder = PdfSessionHolder(
            createTempFile = { tempFile },
            openDescriptor = {
                descriptorOpened = true
                FakeDescriptor()
            },
            openEngine = { FakeEngine() },
            ioDispatcher = dispatcher,
        )

        var caught: Throwable? = null
        try {
            holder.runWithSession(byteArrayOf(1, 2, 3)) {}
        } catch (cause: IOException) {
            caught = cause
        }
        assertNotNull(caught)
        assertFalse(descriptorOpened)
        assertEquals(1, tempFile.deleteCount.get())
    }

    @Test
    fun sessionHolder_cleansUpExactlyOnce_onEngineOpenFailureAndZeroPages() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val file1 = FakeTempFile()
        val desc1 = FakeDescriptor()
        val failingHolder = PdfSessionHolder(
            createTempFile = { file1 },
            openDescriptor = { desc1 },
            openEngine = { throw SecurityException("password protected") },
            ioDispatcher = dispatcher,
        )
        var securityCaught = false
        try {
            failingHolder.runWithSession(byteArrayOf(1)) {}
        } catch (_: SecurityException) {
            securityCaught = true
        }
        assertTrue(securityCaught)
        assertEquals(1, desc1.closeCount.get())
        assertEquals(1, file1.deleteCount.get())

        val file2 = FakeTempFile()
        val desc2 = FakeDescriptor()
        val emptyEngine = FakeEngine(pageCount = 0)
        val emptyHolder = PdfSessionHolder(
            createTempFile = { file2 },
            openDescriptor = { desc2 },
            openEngine = { emptyEngine },
            ioDispatcher = dispatcher,
        )
        val opened = emptyHolder.runWithSession(byteArrayOf(1)) {
            throw AssertionError("onOpened must not run for 0-page PDF")
        }
        assertFalse(opened)
        assertEquals(1, emptyEngine.closeCount.get())
        assertEquals(1, desc2.closeCount.get())
        assertEquals(1, file2.deleteCount.get())
    }

    @Test
    fun sessionHolder_cleansUpExactlyOnce_whenCancelledMidOpen() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val file = FakeTempFile()
        val descriptor = FakeDescriptor()
        val engine = FakeEngine(pageCount = 3)
        var onOpenedCalled = false
        lateinit var job: kotlinx.coroutines.Job

        val holder = PdfSessionHolder(
            createTempFile = { file },
            openDescriptor = { descriptor },
            openEngine = {
                // Cancel the parent coroutine while openEngine is finishing inside withContext(IO)
                job.cancel()
                engine
            },
            ioDispatcher = dispatcher,
        )

        job = launch {
            holder.runWithSession(byteArrayOf(1, 2, 3)) {
                onOpenedCalled = true
            }
        }
        advanceUntilIdle()

        assertFalse("onOpened must not run after cancellation", onOpenedCalled)
        assertEquals(1, engine.closeCount.get())
        assertEquals(1, descriptor.closeCount.get())
        assertEquals(1, file.deleteCount.get())
    }

    @Test
    fun session_serializesCloseWithInFlightPageRender_soRendererNeverClosesWithOpenPage() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val file = FakeTempFile()
        val descriptor = FakeDescriptor()
        val engine = FakeEngine(pageCount = 2)
        val sessionReady = CompletableDeferred<PdfSession>()
        val pageEntered = CompletableDeferred<Unit>()
        val allowPageFinish = CompletableDeferred<Unit>()
        val dismissSignal = CompletableDeferred<Unit>()

        val holder = PdfSessionHolder(
            createTempFile = { file },
            openDescriptor = { descriptor },
            openEngine = { engine },
            ioDispatcher = dispatcher,
        )

        val ownerJob = launch {
            holder.runWithSession(byteArrayOf(1, 2, 3)) { session ->
                sessionReady.complete(session)
                dismissSignal.await()
            }
        }

        val session = sessionReady.await()

        val renderJob = async {
            session.withPage(0) { page ->
                pageEntered.complete(Unit)
                allowPageFinish.await()
                page.width
            }
        }

        advanceUntilIdle()
        pageEntered.await()
        assertEquals(1, engine.openPages.get())

        // Trigger close while page 0 is still open.
        dismissSignal.complete(Unit)
        advanceUntilIdle()
        // Close must be waiting on the mutex because page 0 is still open.
        assertEquals(0, engine.closeCount.get())
        assertFalse(engine.closedWhilePageOpen)

        // Let the page finish and close.
        allowPageFinish.complete(Unit)
        advanceUntilIdle()
        assertEquals(612, renderJob.await())
        ownerJob.join()

        assertFalse("renderer must never close while a page is open", engine.closedWhilePageOpen)
        assertEquals(0, engine.openPages.get())
        assertEquals(1, engine.closeCount.get())
        assertEquals(1, descriptor.closeCount.get())
        assertEquals(1, file.deleteCount.get())

        // Subsequent withPage calls after close return null without touching engine.
        assertNull(session.withPage(0) { it.width })
    }

    @Test
    fun session_closesPageAndReleasesMutex_whenRenderThrowsOomOrIoError() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val file = FakeTempFile()
        val descriptor = FakeDescriptor()
        val engine = FakeEngine(pageCount = 1)
        val holder = PdfSessionHolder(
            createTempFile = { file },
            openDescriptor = { descriptor },
            openEngine = { engine },
            ioDispatcher = dispatcher,
        )

        var oomCaught = false
        holder.runWithSession(byteArrayOf(1, 2, 3)) { session ->
            try {
                session.withPage(0) {
                    throw OutOfMemoryError("simulated huge bitmap OOM")
                }
            } catch (_: OutOfMemoryError) {
                oomCaught = true
            }
            assertEquals("page must be closed after OOM", 0, engine.openPages.get())
        }

        assertTrue(oomCaught)
        assertFalse(engine.closedWhilePageOpen)
        assertEquals(1, engine.closeCount.get())
        assertEquals(1, descriptor.closeCount.get())
        assertEquals(1, file.deleteCount.get())
    }

    @Test
    fun sessionHolder_cleansUpExactlyOnce_whenCancelledDuringWriteOrClosedTwice() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        var descriptorOpened = false
        lateinit var writeJob: kotlinx.coroutines.Job
        val trackedFile = FakeTempFile(onWrite = { writeJob.cancel() })
        val trackedHolder = PdfSessionHolder(
            createTempFile = { trackedFile },
            openDescriptor = {
                descriptorOpened = true
                FakeDescriptor()
            },
            openEngine = { FakeEngine() },
            ioDispatcher = dispatcher,
        )
        writeJob = launch {
            trackedHolder.runWithSession(byteArrayOf(1, 2, 3)) {}
        }
        advanceUntilIdle()
        assertFalse(descriptorOpened)
        assertEquals(1, trackedFile.deleteCount.get())

        // Verify PdfSession.close() is idempotent (resources released exactly once even if called twice)
        val file = FakeTempFile()
        val desc = FakeDescriptor()
        val eng = FakeEngine(pageCount = 1)
        val session = PdfSession(file, desc, eng, ioDispatcher = dispatcher)
        session.close()
        session.close()
        assertEquals(1, eng.closeCount.get())
        assertEquals(1, desc.closeCount.get())
        assertEquals(1, file.deleteCount.get())
    }
}
