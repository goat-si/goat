package si.goat.mobile.features.richcontent.media

import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import java.io.File
import java.nio.file.Files

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class PdfPreviewSessionRobolectricTest {
    // Compose state written here posts to the main looper once Compose's snapshot observer runs. Run it
    // before Robolectric's reset drops it and leaves Compose's main dispatcher stuck for later classes.
    @org.junit.After
    fun drainMainLooper() {
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(16))
    }


    @Test
    fun androidPdfSessionHolder_deletesTempFileAfterOpenFailureOrZeroPageShadow() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val cacheDir = Files.createTempDirectory("pdf-session-test").toFile()
        try {
            val holder = createAndroidPdfSessionHolder(cacheDir, ioDispatcher = dispatcher)
            val pdfFolder = File(cacheDir, PDF_CACHE_FOLDER)

            // Invalid bytes: must not open a session and must leave zero temp files on disk.
            val invalidOpened = runCatching {
                holder.runWithSession("not a pdf".toByteArray()) {}
            }.getOrDefault(false)
            assertFalse("invalid PDF bytes must not open a session", invalidOpened)
            assertEquals(0, pdfFolder.listFiles()?.size ?: 0)

            // Minimal PDF header bytes through the real Android File + ParcelFileDescriptor + PdfRenderer
            // adapter path; guarantees temp file cleanup in cacheDir/rich-content-pdf on exit.
            val minimalPdfBytes = "%PDF-1.4\n%%EOF\n".toByteArray()
            runCatching {
                holder.runWithSession(minimalPdfBytes) {}
            }
            assertEquals(0, pdfFolder.listFiles()?.size ?: 0)
        } finally {
            cacheDir.deleteRecursively()
        }
    }
}
