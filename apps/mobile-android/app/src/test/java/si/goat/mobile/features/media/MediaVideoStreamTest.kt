package si.goat.mobile.features.media

import java.io.ByteArrayInputStream
import java.io.InputStream
import java.nio.file.Files
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.core.media.MediaByteStream
import si.goat.mobile.features.media.studio.cacheHostVideoStream

/** Host videos stream to the bounded cache file and are never held whole in memory (RN lib/environmentMediaUri.ts:110). */
class MediaVideoStreamTest {
    private class CountingStream(private val size: Long) : InputStream() {
        var readCount = 0L
        var closed = false
        override fun read(): Int = if (readCount >= size) -1 else { readCount++; 0 }
        override fun read(b: ByteArray, off: Int, len: Int): Int {
            if (readCount >= size) return -1
            val n = minOf(len.toLong(), size - readCount).toInt()
            readCount += n
            return n
        }
        override fun close() { closed = true }
    }

    @Test
    fun declaredLengthOverTheCapIsRefusedWithoutReading() {
        val dir = Files.createTempDirectory("a8-video").toFile()
        val stream = CountingStream(10)
        val result = cacheHostVideoStream(dir, "clip.mp4", MediaByteStream(stream, "video/mp4", contentLength = 2_000L), maxBytes = 1_000L)
        assertTrue(result.isFailure)
        assertEquals(0L, stream.readCount)
        assertTrue(stream.closed)
        dir.deleteRecursively()
    }

    @Test
    fun undeclaredLengthStopsJustPastTheCapAndLeavesNoFile() {
        val dir = Files.createTempDirectory("a8-video").toFile()
        val stream = CountingStream(50_000_000L)
        val result = cacheHostVideoStream(dir, "clip.mp4", MediaByteStream(stream, "video/mp4", contentLength = null), maxBytes = 1_000L)
        assertTrue(result.isFailure)
        assertTrue(stream.readCount <= 1_001L)
        assertTrue(stream.closed)
        assertFalse(dir.walkTopDown().any { it.isFile })
        dir.deleteRecursively()
    }

    @Test
    fun aVideoWithinTheCapLandsInTheCacheFile() {
        val dir = Files.createTempDirectory("a8-video").toFile()
        val bytes = ByteArray(700) { it.toByte() }
        val result = cacheHostVideoStream(dir, "clip.mp4", MediaByteStream(ByteArrayInputStream(bytes), "video/mp4", 700L), maxBytes = 1_000L)
        assertTrue(result.getOrThrow().readBytes().contentEquals(bytes))
        dir.deleteRecursively()
    }

    private class ThrowingCloseStream(bytes: ByteArray) : InputStream() {
        private val inner = ByteArrayInputStream(bytes)
        override fun read(): Int = inner.read()
        override fun read(b: ByteArray, off: Int, len: Int): Int = inner.read(b, off, len)
        override fun close() { throw java.io.IOException("connection reset on close") }
    }

    @Test
    fun aCloseFailureAfterACompleteCopyNeitherThrowsNorLosesTheFile() {
        val dir = Files.createTempDirectory("a8-video").toFile()
        val bytes = ByteArray(700) { it.toByte() }
        val result = cacheHostVideoStream(dir, "clip.mp4", MediaByteStream(ThrowingCloseStream(bytes), "video/mp4", null), maxBytes = 1_000L)
        assertTrue(result.getOrThrow().readBytes().contentEquals(bytes))
        dir.deleteRecursively()
    }

    @Test
    fun aCloseFailureAfterAnOversizedBodyFailsAndLeavesNoFile() {
        val dir = Files.createTempDirectory("a8-video").toFile()
        val result = cacheHostVideoStream(dir, "clip.mp4", MediaByteStream(ThrowingCloseStream(ByteArray(2_000)), "video/mp4", null), maxBytes = 1_000L)
        assertTrue(result.isFailure)
        assertFalse(dir.walkTopDown().any { it.isFile })
        dir.deleteRecursively()
    }
}
