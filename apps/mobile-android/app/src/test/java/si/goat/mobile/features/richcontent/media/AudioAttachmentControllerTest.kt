package si.goat.mobile.features.richcontent.media

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import java.io.File
import java.nio.file.Files

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class AudioAttachmentControllerTest {
    // Compose state written here posts to the main looper once Compose's snapshot observer runs. Run it
    // before Robolectric's reset drops it and leaves Compose's main dispatcher stuck for later classes.
    @org.junit.After
    fun drainMainLooper() {
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(16))
    }


    private class FakeAudioEngine : AudioPlayerEngine {
        var preparedFile: File? = null
        var onPreparedCallback: ((Int) -> Unit)? = null
        var onCompletionCallback: (() -> Unit)? = null
        var onErrorCallback: (() -> Unit)? = null
        var startCount = 0
        var pauseCount = 0
        var releaseCount = 0
        var failNextSeek = false
        override var currentPositionMs: Int = 0
        override var durationMs: Int = 0
        override var isPlaying: Boolean = false

        override fun prepare(
            file: File,
            onPrepared: (durationMs: Int) -> Unit,
            onCompletion: () -> Unit,
            onError: () -> Unit,
        ) {
            preparedFile = file
            onPreparedCallback = onPrepared
            onCompletionCallback = onCompletion
            onErrorCallback = onError
        }

        fun finishPrepare(duration: Int) {
            durationMs = duration
            onPreparedCallback?.invoke(duration)
        }

        fun triggerCompletion() {
            isPlaying = false
            currentPositionMs = durationMs
            onCompletionCallback?.invoke()
        }

        fun triggerError() {
            isPlaying = false
            onErrorCallback?.invoke()
        }

        override fun start() {
            startCount++
            isPlaying = true
        }

        override fun pause() {
            pauseCount++
            isPlaying = false
        }

        override fun seekTo(positionMs: Int) {
            if (failNextSeek) {
                failNextSeek = false
                throw IllegalStateException("seek failed")
            }
            currentPositionMs = positionMs
        }

        override fun release() {
            releaseCount++
            isPlaying = false
        }
    }

    @Test
    fun formatAudioTimestamp_matchesRnFormat() {
        assertEquals("0:00", formatAudioTimestamp(0))
        assertEquals("0:00", formatAudioTimestamp(-10))
        assertEquals("0:05", formatAudioTimestamp(5))
        assertEquals("1:00", formatAudioTimestamp(60))
        assertEquals("2:09", formatAudioTimestamp(129))
        assertEquals("0:15", formatAudioTimestampMs(15_900))
    }

    @Test
    fun controllerStateMachine_playPauseSeekCompletionBackgroundAndDispose() {
        val cacheDir = Files.createTempDirectory("audio-ctrl-test").toFile()
        val engine = FakeAudioEngine()
        val controller = AudioPlaybackController(cacheDir = cacheDir, engine = engine)
        try {
            assertEquals(AudioPlaybackPhase.IDLE, controller.state.value.phase)

            // Load writes temp file and enters LOADING.
            controller.loadBytes("fake-mp3-bytes".toByteArray(), "memo.mp3", autoPlay = false)
            assertEquals(AudioPlaybackPhase.LOADING, controller.state.value.phase)
            val tempFile = controller.activeTempFile
            assertNotNull("Temp audio file must be created in cache", tempFile)
            assertTrue(tempFile!!.isFile)
            assertEquals(tempFile, engine.preparedFile)

            // Prepare completes -> READY (not auto-playing).
            engine.finishPrepare(duration = 45_000)
            assertEquals(AudioPlaybackPhase.READY, controller.state.value.phase)
            assertFalse(controller.state.value.isPlaying)
            assertEquals(45_000, controller.state.value.durationMs)

            // Play starts playback and advances progress.
            controller.togglePlayPause()
            assertTrue(controller.state.value.isPlaying)
            assertEquals(1, engine.startCount)

            engine.currentPositionMs = 20_000
            controller.refreshProgress()
            assertEquals(20_000, controller.state.value.currentPositionMs)

            // Seek -15s and +15s clamp to 0..durationMs.
            controller.seekBy(-AUDIO_SEEK_STEP_MS)
            assertEquals(5_000, controller.state.value.currentPositionMs)
            controller.seekBy(-AUDIO_SEEK_STEP_MS)
            assertEquals(0, controller.state.value.currentPositionMs)
            controller.seekTo(40_000)
            controller.seekBy(AUDIO_SEEK_STEP_MS)
            assertEquals(45_000, controller.state.value.currentPositionMs)

            // Background pauses active playback.
            controller.onBackgrounded()
            assertFalse(controller.state.value.isPlaying)
            assertEquals(1, engine.pauseCount)

            // Play again, finish playback, then play restarts from 0.
            controller.play()
            assertTrue(controller.state.value.isPlaying)
            engine.triggerCompletion()
            assertFalse(controller.state.value.isPlaying)
            assertTrue(controller.state.value.didFinish)

            controller.play()
            assertTrue(controller.state.value.isPlaying)
            assertFalse(controller.state.value.didFinish)
            assertEquals(0, controller.state.value.currentPositionMs)

            // Seek error sets hasError without crashing.
            engine.failNextSeek = true
            controller.seekBy(AUDIO_SEEK_STEP_MS)
            assertTrue(controller.state.value.hasError)

            // Release disposes engine and deletes temp file.
            controller.release()
            assertEquals(AudioPlaybackPhase.RELEASED, controller.state.value.phase)
            assertEquals(1, engine.releaseCount)
            assertFalse("Temp audio file must be deleted on dispose", tempFile.exists())
            assertNull(controller.activeTempFile)

            // Post-release calls are safe no-ops.
            controller.play()
            controller.seekBy(AUDIO_SEEK_STEP_MS)
            assertEquals(AudioPlaybackPhase.RELEASED, controller.state.value.phase)
        } finally {
            cacheDir.deleteRecursively()
        }
    }

    @Test
    fun controllerStateMachine_autoPlayAndErrorTransitions() {
        val cacheDir = Files.createTempDirectory("audio-ctrl-auto").toFile()
        val engine = FakeAudioEngine()
        val controller = AudioPlaybackController(cacheDir = cacheDir, engine = engine)
        try {
            // Empty bytes transition directly to ERROR without leaking a temp file.
            controller.loadBytes(ByteArray(0), "empty.mp3", autoPlay = true)
            assertEquals(AudioPlaybackPhase.ERROR, controller.state.value.phase)
            assertTrue(controller.state.value.hasError)
            assertNull(controller.activeTempFile)

            // Valid bytes with autoPlay = true start immediately upon prepare.
            controller.loadBytes(byteArrayOf(1, 2, 3, 4), "clip.m4a", autoPlay = true)
            assertEquals(AudioPlaybackPhase.LOADING, controller.state.value.phase)
            assertTrue(controller.state.value.playRequested)

            engine.finishPrepare(duration = 10_000)
            assertTrue(controller.state.value.isPlaying)
            assertEquals(1, engine.startCount)

            // MediaPlayer error stops playback and surfaces hasError.
            engine.triggerError()
            assertEquals(AudioPlaybackPhase.ERROR, controller.state.value.phase)
            assertFalse(controller.state.value.isPlaying)
            assertTrue(controller.state.value.hasError)

            controller.release()
        } finally {
            cacheDir.deleteRecursively()
        }
    }

    @Test
    fun androidMediaPlayerEngine_realPlatformAdapterHandlesReleaseAndCleanup() {
        val cacheDir = Files.createTempDirectory("audio-platform-test").toFile()
        val controller = AudioPlaybackController(cacheDir = cacheDir)
        try {
            controller.loadBytes(byteArrayOf(0x49, 0x44, 0x33, 0x03), "sample.mp3", autoPlay = false)
            val tempFile = controller.activeTempFile
            assertNotNull(tempFile)
            assertTrue(tempFile!!.exists())

            controller.release()
            assertEquals(AudioPlaybackPhase.RELEASED, controller.state.value.phase)
            assertFalse("Temp file must be deleted after release", tempFile.exists())
        } finally {
            cacheDir.deleteRecursively()
        }
    }
}
