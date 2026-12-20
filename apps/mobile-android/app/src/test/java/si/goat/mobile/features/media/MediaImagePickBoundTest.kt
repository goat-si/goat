package si.goat.mobile.features.media

import java.io.ByteArrayInputStream
import java.io.IOException
import java.io.InputStream
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.media.studio.MEDIA_MAX_IMAGE_BYTES
import si.goat.mobile.features.media.studio.PickedImageReadResult
import si.goat.mobile.features.media.studio.readBoundedImageStream

class MediaImagePickBoundTest {

    private class CountingPatternInputStream(
        private val totalBytes: Long,
        private val failAfterBytes: Long? = null,
    ) : InputStream() {
        var bytesRead: Long = 0L
            private set

        override fun read(): Int {
            val single = ByteArray(1)
            val n = read(single, 0, 1)
            return if (n <= 0) -1 else (single[0].toInt() and 0xFF)
        }

        override fun read(b: ByteArray, off: Int, len: Int): Int {
            if (failAfterBytes != null && bytesRead >= failAfterBytes) {
                throw IOException("Simulated stream failure")
            }
            val remaining = totalBytes - bytesRead
            if (remaining <= 0L) return -1
            val maxBeforeFailure = if (failAfterBytes != null) (failAfterBytes - bytesRead) else remaining
            val toRead = minOf(len.toLong(), remaining, maxBeforeFailure).toInt().coerceAtLeast(1)
            for (i in 0 until toRead) {
                b[off + i] = ((bytesRead + i) and 0x7F).toByte()
            }
            bytesRead += toRead
            return toRead
        }
    }

    @Test
    fun imageLimitMatchesRnContract10MiB() {
        assertEquals(10 * 1024 * 1024, MEDIA_MAX_IMAGE_BYTES)
    }

    @Test
    fun rejectsStreamExceedingCapAndStopsReadingImmediately() {
        val cap = 128 * 1024
        val hugeStream = CountingPatternInputStream(totalBytes = 20L * 1024 * 1024)

        val result = readBoundedImageStream(
            input = hugeStream,
            mimeType = "image/png",
            displayName = "panorama.png",
            maxBytes = cap,
        )

        assertTrue("Expected TooLarge but got $result", result is PickedImageReadResult.TooLarge)
        val tooLarge = result as PickedImageReadResult.TooLarge
        assertEquals("'panorama.png' exceeds the 10 MB attachment limit.", tooLarge.message.resolveEnglish())
        assertTrue(
            "Stream read ${hugeStream.bytesRead} bytes, exceeding cap+1 (${cap + 1})",
            hugeStream.bytesRead <= cap + 1L,
        )
    }

    @Test
    fun acceptsStreamExactlyAtCap() {
        val cap = 64 * 1024 + 17
        val exactBytes = ByteArray(cap) { (it % 251).toByte() }

        val result = readBoundedImageStream(
            input = ByteArrayInputStream(exactBytes),
            mimeType = "image/jpeg; charset=binary",
            displayName = "portrait.jpg",
            maxBytes = cap,
        )

        assertTrue("Expected Success but got $result", result is PickedImageReadResult.Success)
        val ok = result as PickedImageReadResult.Success
        assertEquals("image/jpeg", ok.mimeType)
        assertEquals("portrait.jpg", ok.displayName)
        assertArrayEquals(exactBytes, ok.bytes)
    }

    @Test
    fun rejectsEmptyAndUnreadableStreamsWithRnCopy() {
        val emptyResult = readBoundedImageStream(
            input = ByteArrayInputStream(ByteArray(0)),
            mimeType = "image/png",
            displayName = "empty.png",
        )
        assertTrue(emptyResult is PickedImageReadResult.Unreadable)
        assertEquals("Failed to read 'empty.png'.", (emptyResult as PickedImageReadResult.Unreadable).message.resolveEnglish())

        val failingStream = CountingPatternInputStream(totalBytes = 10_000L, failAfterBytes = 1024L)
        val failResult = readBoundedImageStream(
            input = failingStream,
            mimeType = "image/webp",
            displayName = "broken.webp",
        )
        assertTrue(failResult is PickedImageReadResult.Unreadable)
        assertEquals("Failed to read 'broken.webp'.", (failResult as PickedImageReadResult.Unreadable).message.resolveEnglish())
    }

    @Test
    fun rejectsUnsupportedMimeWithoutReadingStream() {
        val stream = CountingPatternInputStream(totalBytes = 5_000L)

        val result = readBoundedImageStream(
            input = stream,
            mimeType = "application/pdf",
            displayName = "spec.pdf",
        )

        assertTrue(result is PickedImageReadResult.UnsupportedType)
        assertEquals(
            "Unsupported file type for 'spec.pdf'.",
            (result as PickedImageReadResult.UnsupportedType).message.resolveEnglish(),
        )
        assertEquals(0L, stream.bytesRead)
    }
}
