package si.goat.mobile.features.media

import java.io.ByteArrayInputStream
import java.io.File
import java.io.InputStream
import java.nio.file.Files
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.media.studio.MAX_VIDEO_CACHE_BYTES
import si.goat.mobile.features.media.studio.MEDIA_VIDEO_CACHE_SUBDIR
import si.goat.mobile.features.media.studio.MediaVideoLoadStatus
import si.goat.mobile.features.media.studio.MediaVideoPlaybackState
import si.goat.mobile.features.media.studio.deleteVideoCacheFile
import si.goat.mobile.features.media.studio.isDirectPlayableVideoUrl
import si.goat.mobile.features.media.studio.writeBoundedVideoCacheFile

class MediaVideoPlayerTest {

    private class CountingVideoStream(private val totalBytes: Long) : InputStream() {
        var bytesRead: Long = 0L
            private set

        override fun read(): Int {
            if (bytesRead >= totalBytes) return -1
            bytesRead += 1
            return 0x2A
        }

        override fun read(b: ByteArray, off: Int, len: Int): Int {
            val remaining = totalBytes - bytesRead
            if (remaining <= 0L) return -1
            val count = minOf(len.toLong(), remaining).toInt()
            for (i in 0 until count) b[off + i] = ((bytesRead + i) and 0x7F).toByte()
            bytesRead += count
            return count
        }
    }

    @Test
    fun videoCacheLimitMatchesTheHostsVideoLimitAndDirectUriDetectionExcludesPenInvalid() {
        assertEquals("MAX_GENERATED_VIDEO_BYTES in Rust", 100L * 1024L * 1024L, MAX_VIDEO_CACHE_BYTES)

        assertTrue(isDirectPlayableVideoUrl("https://cdn.example.com/clip.mp4"))
        assertTrue(isDirectPlayableVideoUrl("http://192.168.1.10:3000/clip.mp4"))
        assertTrue(isDirectPlayableVideoUrl("file:///data/user/0/cache/clip.mp4"))
        assertTrue(isDirectPlayableVideoUrl("content://media/external/video/42"))

        assertFalse(isDirectPlayableVideoUrl("http://pen.invalid/api/media-gen/file/media-3"))
        assertFalse(isDirectPlayableVideoUrl("/api/media-gen/file/media-3"))
        assertFalse(isDirectPlayableVideoUrl("   "))
    }

    @Test
    fun boundedVideoCacheFileWritesDeletesOnDisposeAndRejectsOverCap() {
        val tempRoot = Files.createTempDirectory("goat-video-cache-test").toFile()
        try {
            val payload = ByteArray(4096) { (it % 199).toByte() }
            val created = writeBoundedVideoCacheFile(
                cacheRoot = tempRoot,
                fileName = "paper-courtyard.mp4",
                input = ByteArrayInputStream(payload),
                maxBytes = 8192L,
            )
            assertTrue("Expected cached file creation to succeed: $created", created.isSuccess)
            val file = created.getOrThrow()
            assertTrue(file.exists())
            assertTrue(file.name.endsWith(".mp4"))
            assertArrayEquals(payload, file.readBytes())

            deleteVideoCacheFile(file)
            assertFalse(file.exists())

            // Exceeding cap stops reading immediately and leaves no temp files behind.
            val huge = CountingVideoStream(totalBytes = 1024L * 1024L)
            val overCap = writeBoundedVideoCacheFile(
                cacheRoot = tempRoot,
                fileName = "huge.mp4",
                input = huge,
                maxBytes = 16_384L,
            )
            assertTrue(overCap.isFailure)
            assertTrue("Read ${huge.bytesRead} bytes past 16384 cap", huge.bytesRead <= 16_384L + 1L)
            val leftover = File(tempRoot, MEDIA_VIDEO_CACHE_SUBDIR).listFiles().orEmpty()
            assertTrue("Expected no leftover cache files, found ${leftover.map { it.name }}", leftover.isEmpty())

            // Empty stream is rejected and leaves no files behind.
            val empty = writeBoundedVideoCacheFile(
                cacheRoot = tempRoot,
                fileName = "empty.mp4",
                input = ByteArrayInputStream(ByteArray(0)),
                maxBytes = 8192L,
            )
            assertTrue(empty.isFailure)
            assertTrue(File(tempRoot, MEDIA_VIDEO_CACHE_SUBDIR).listFiles().orEmpty().isEmpty())
        } finally {
            tempRoot.deleteRecursively()
        }
    }

    @Test
    fun playbackStateMachineHandlesPlayPauseLifecyclePausePageSwitchAndRetry() {
        val initial = MediaVideoPlaybackState.initial(fallbackDurationMs = 8_000L)
        assertEquals(MediaVideoLoadStatus.LOADING, initial.status)
        assertFalse(initial.isPlaying)
        assertFalse(initial.playRequested)
        assertEquals(8_000L, initial.durationMs)

        // Expanded viewer stays paused on prepare unless user requested play (matches RN).
        val ready = initial.onPrepared(durationMs = 8_200L, active = true)
        assertEquals(MediaVideoLoadStatus.READY, ready.status)
        assertEquals(8_200L, ready.durationMs)
        assertFalse(ready.isPlaying)

        // Play / pause toggle.
        val playing = ready.onTogglePlayPause(active = true)
        assertTrue(playing.isPlaying)
        assertTrue(playing.playRequested)

        // Lifecycle ON_PAUSE pauses immediately.
        val lifecyclePaused = playing.onLifecyclePause()
        assertFalse(lifecyclePaused.isPlaying)
        assertFalse(lifecyclePaused.playRequested)

        // Resume, then swipe to another pager page (!active) -> pauses immediately.
        val resumed = lifecyclePaused.onTogglePlayPause(active = true)
        assertTrue(resumed.isPlaying)
        val inactivePaused = resumed.onActiveChanged(active = false)
        assertFalse(inactivePaused.isPlaying)
        assertFalse(inactivePaused.playRequested)

        // Playback completion resets playing state and position.
        val completed = resumed.onCompleted()
        assertFalse(completed.isPlaying)
        assertFalse(completed.playRequested)
        assertEquals(0L, completed.positionMs)

        // Error -> Retry increments attempt and enters LOADING.
        val failed = resumed.onError()
        assertEquals(MediaVideoLoadStatus.ERROR, failed.status)
        assertFalse(failed.isPlaying)
        val retrying = failed.onRetry()
        assertEquals(MediaVideoLoadStatus.LOADING, retrying.status)
        assertEquals(failed.attempt + 1, retrying.attempt)
    }
}
