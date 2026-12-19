package si.goat.mobile.features.richcontent.media

import kotlinx.coroutines.CancellationException
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import java.io.File
import java.io.IOException
import java.nio.file.Files
import java.util.Collections
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicReference

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class AudioTempFileLifecycleTest {
    // Compose state written here posts to the main looper once Compose's snapshot observer runs. Run it
    // before Robolectric's reset drops it and leaves Compose's main dispatcher stuck for later classes.
    @org.junit.After
    fun drainMainLooper() {
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(16))
    }


    private class RecordingAudioEngine(
        private val onPrepareEnter: (() -> Unit)? = null,
    ) : AudioPlayerEngine {
        val events: MutableList<String> = Collections.synchronizedList(mutableListOf())
        val prepareCount = AtomicInteger(0)
        val releaseCount = AtomicInteger(0)
        val startCount = AtomicInteger(0)
        val preparedFile = AtomicReference<File?>(null)
        val onPreparedCallback = AtomicReference<((Int) -> Unit)?>(null)
        val onCompletionCallback = AtomicReference<(() -> Unit)?>(null)
        val onErrorCallback = AtomicReference<(() -> Unit)?>(null)

        override var currentPositionMs: Int = 0
        override var durationMs: Int = 0
        override var isPlaying: Boolean = false

        override fun prepare(
            file: File,
            onPrepared: (durationMs: Int) -> Unit,
            onCompletion: () -> Unit,
            onError: () -> Unit,
        ) {
            events.add("prepare:start")
            prepareCount.incrementAndGet()
            preparedFile.set(file)
            onPreparedCallback.set(onPrepared)
            onCompletionCallback.set(onCompletion)
            onErrorCallback.set(onError)
            onPrepareEnter?.invoke()
            events.add("prepare:end")
        }

        override fun start() {
            events.add("start")
            startCount.incrementAndGet()
            isPlaying = true
        }

        override fun pause() {
            events.add("pause")
            isPlaying = false
        }

        override fun seekTo(positionMs: Int) {
            currentPositionMs = positionMs
        }

        override fun release() {
            events.add("release")
            releaseCount.incrementAndGet()
            isPlaying = false
        }
    }

    private fun listAudioCacheFiles(cacheDir: File): List<File> =
        File(cacheDir, AUDIO_CACHE_FOLDER).listFiles()?.toList().orEmpty()

    private fun awaitThreadBlocked(thread: Thread) {
        val deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(5)
        while (thread.state != Thread.State.BLOCKED &&
            thread.state != Thread.State.TERMINATED &&
            System.nanoTime() < deadline
        ) {
            Thread.yield()
        }
    }

    @Test
    fun releaseDuringWrite_deletesTempFileAndNeverPrepares() {
        val cacheDir = Files.createTempDirectory("audio-release-write").toFile()
        val enteredWrite = CountDownLatch(1)
        val releaseDone = CountDownLatch(1)
        val writtenFileRef = AtomicReference<File?>(null)
        val workerError = AtomicReference<Throwable?>(null)

        val engine = RecordingAudioEngine()
        val controller = AudioPlaybackController(
            cacheDir = cacheDir,
            engine = engine,
            fileWriter = { target, bytes ->
                target.writeBytes(bytes)
                writtenFileRef.set(target)
                enteredWrite.countDown()
                assertTrue("Timed out waiting for release", releaseDone.await(5, TimeUnit.SECONDS))
            },
        )

        try {
            val worker = Thread {
                try {
                    controller.loadBytes(byteArrayOf(1, 2, 3, 4), "voice.mp3", autoPlay = true)
                } catch (t: Throwable) {
                    workerError.set(t)
                }
            }
            worker.start()

            assertTrue("Worker did not enter fileWriter", enteredWrite.await(5, TimeUnit.SECONDS))
            controller.release()
            releaseDone.countDown()
            worker.join(5_000)

            assertFalse("Worker thread did not finish", worker.isAlive)
            assertNull("Worker threw unexpectedly: ${workerError.get()}", workerError.get())

            val writtenFile = writtenFileRef.get()
            assertNotNull("Expected fileWriter to create target file", writtenFile)
            assertFalse("Temp audio file must be deleted after release during write", writtenFile!!.exists())
            assertTrue(
                "No orphaned files may remain in audio cache folder",
                listAudioCacheFiles(cacheDir).isEmpty(),
            )
            assertEquals("Engine must never prepare after release", 0, engine.prepareCount.get())
            assertEquals("Engine must be released once", 1, engine.releaseCount.get())
            assertNull(controller.activeTempFile)
            assertEquals(AudioPlaybackPhase.RELEASED, controller.state.value.phase)
        } finally {
            cacheDir.deleteRecursively()
        }
    }

    @Test
    fun releaseDuringPrepare_serializesWithEngineAndDeletesTempFile() {
        val cacheDir = Files.createTempDirectory("audio-release-prepare").toFile()
        val enteredPrepare = CountDownLatch(1)
        val allowPrepareExit = CountDownLatch(1)
        val releaseStarted = CountDownLatch(1)
        val workerError = AtomicReference<Throwable?>(null)
        val releaserError = AtomicReference<Throwable?>(null)

        val engine = RecordingAudioEngine(
            onPrepareEnter = {
                enteredPrepare.countDown()
                assertTrue("Timed out waiting to exit prepare", allowPrepareExit.await(5, TimeUnit.SECONDS))
            },
        )
        val controller = AudioPlaybackController(cacheDir = cacheDir, engine = engine)

        try {
            val worker = Thread {
                try {
                    controller.loadBytes(byteArrayOf(5, 6, 7, 8), "memo.m4a", autoPlay = true)
                } catch (t: Throwable) {
                    workerError.set(t)
                }
            }
            worker.start()
            assertTrue("Worker did not enter engine.prepare", enteredPrepare.await(5, TimeUnit.SECONDS))

            val releaser = Thread {
                try {
                    releaseStarted.countDown()
                    controller.release()
                } catch (t: Throwable) {
                    releaserError.set(t)
                }
            }
            releaser.start()
            assertTrue("Releaser thread did not start", releaseStarted.await(5, TimeUnit.SECONDS))
            awaitThreadBlocked(releaser)

            // Release must wait for prepare rather than overlapping with engine.prepare.
            assertEquals("Release must serialize after prepare", 0, engine.releaseCount.get())

            allowPrepareExit.countDown()
            worker.join(5_000)
            releaser.join(5_000)

            assertFalse("Worker thread did not finish", worker.isAlive)
            assertFalse("Releaser thread did not finish", releaser.isAlive)
            assertNull("Worker threw: ${workerError.get()}", workerError.get())
            assertNull("Releaser threw: ${releaserError.get()}", releaserError.get())

            assertEquals(
                listOf("prepare:start", "prepare:end", "release"),
                engine.events.toList(),
            )
            assertEquals(AudioPlaybackPhase.RELEASED, controller.state.value.phase)
            assertNull(controller.activeTempFile)
            assertTrue(
                "Temp audio file must be deleted after serialized release",
                listAudioCacheFiles(cacheDir).isEmpty(),
            )

            // Late engine callbacks after release must be ignored completely.
            engine.onPreparedCallback.get()?.invoke(15_000)
            engine.onCompletionCallback.get()?.invoke()
            engine.onErrorCallback.get()?.invoke()
            assertEquals(0, engine.startCount.get())
            assertEquals(AudioPlaybackPhase.RELEASED, controller.state.value.phase)
        } finally {
            cacheDir.deleteRecursively()
        }
    }

    @Test
    fun failingWrite_deletesPartialFileAndTransitionsToError() {
        val cacheDir = Files.createTempDirectory("audio-failing-write").toFile()
        val partialFileRef = AtomicReference<File?>(null)
        val engine = RecordingAudioEngine()
        val controller = AudioPlaybackController(
            cacheDir = cacheDir,
            engine = engine,
            fileWriter = { target, _ ->
                target.writeBytes(byteArrayOf(0x49, 0x44))
                partialFileRef.set(target)
                throw IOException("simulated disk full")
            },
        )

        try {
            controller.loadBytes(byteArrayOf(1, 2, 3, 4), "broken.mp3", autoPlay = true)

            val partialFile = partialFileRef.get()
            assertNotNull("Expected fileWriter to create a partial file before failing", partialFile)
            assertFalse("Partial audio file must be deleted on write failure", partialFile!!.exists())
            assertTrue(
                "No partial files may remain in audio cache folder",
                listAudioCacheFiles(cacheDir).isEmpty(),
            )
            assertEquals(0, engine.prepareCount.get())
            assertNull(controller.activeTempFile)
            assertEquals(AudioPlaybackPhase.ERROR, controller.state.value.phase)
            assertTrue(controller.state.value.hasError)
            assertFalse(controller.state.value.playRequested)
        } finally {
            cacheDir.deleteRecursively()
        }
    }

    @Test
    fun cancelledWrite_deletesPartialFileAndRethrowsCancellation() {
        val cacheDir = Files.createTempDirectory("audio-cancelled-write").toFile()
        val partialFileRef = AtomicReference<File?>(null)
        val engine = RecordingAudioEngine()
        val controller = AudioPlaybackController(
            cacheDir = cacheDir,
            engine = engine,
            fileWriter = { target, _ ->
                target.writeBytes(byteArrayOf(1, 2))
                partialFileRef.set(target)
                throw CancellationException("caller cancelled")
            },
        )

        try {
            try {
                controller.loadBytes(byteArrayOf(1, 2, 3, 4), "cancelled.mp3", autoPlay = false)
                fail("Expected CancellationException to propagate")
            } catch (_: CancellationException) {
                // Expected.
            }

            val partialFile = partialFileRef.get()
            assertNotNull(partialFile)
            assertFalse("Partial audio file must be deleted on cancellation", partialFile!!.exists())
            assertTrue(listAudioCacheFiles(cacheDir).isEmpty())
            assertEquals(0, engine.prepareCount.get())
            assertNull(controller.activeTempFile)
        } finally {
            cacheDir.deleteRecursively()
        }
    }

    @Test
    fun supersededLoadDuringWrite_deletesStaleFileAndKeepsLatest() {
        val cacheDir = Files.createTempDirectory("audio-superseded-write").toFile()
        val firstEnteredWrite = CountDownLatch(1)
        val secondFinished = CountDownLatch(1)
        val writeCalls = AtomicInteger(0)
        val firstFileRef = AtomicReference<File?>(null)
        val secondFileRef = AtomicReference<File?>(null)
        val workerError = AtomicReference<Throwable?>(null)

        val engine = RecordingAudioEngine()
        val controller = AudioPlaybackController(
            cacheDir = cacheDir,
            engine = engine,
            fileWriter = { target, bytes ->
                val callIndex = writeCalls.incrementAndGet()
                target.writeBytes(bytes)
                if (callIndex == 1) {
                    firstFileRef.set(target)
                    firstEnteredWrite.countDown()
                    assertTrue("Timed out waiting for second load", secondFinished.await(5, TimeUnit.SECONDS))
                } else {
                    secondFileRef.set(target)
                }
            },
        )

        try {
            val worker = Thread {
                try {
                    controller.loadBytes(byteArrayOf(1, 1, 1), "first.mp3", autoPlay = false)
                } catch (t: Throwable) {
                    workerError.set(t)
                }
            }
            worker.start()
            assertTrue(firstEnteredWrite.await(5, TimeUnit.SECONDS))

            controller.loadBytes(byteArrayOf(2, 2, 2), "second.mp3", autoPlay = false)
            secondFinished.countDown()
            worker.join(5_000)

            assertFalse(worker.isAlive)
            assertNull(workerError.get())

            val firstFile = firstFileRef.get()!!
            val secondFile = secondFileRef.get()!!
            assertFalse("Superseded first file must be deleted", firstFile.exists())
            assertTrue("Latest second file must remain active", secondFile.exists())
            assertEquals(secondFile, controller.activeTempFile)
            assertEquals(1, engine.prepareCount.get())
            assertEquals(secondFile, engine.preparedFile.get())

            controller.release()
            assertTrue(listAudioCacheFiles(cacheDir).isEmpty())
        } finally {
            cacheDir.deleteRecursively()
        }
    }

    @Test
    fun prepareThrowsSynchronously_deletesTempFileAndTransitionsToError() {
        val cacheDir = Files.createTempDirectory("audio-prepare-throws").toFile()
        val preparedFileRef = AtomicReference<File?>(null)
        val engine = RecordingAudioEngine(
            onPrepareEnter = {
                throw IllegalStateException("MediaPlayer prepare failed")
            },
        )
        val controller = AudioPlaybackController(
            cacheDir = cacheDir,
            engine = engine,
            fileWriter = { target, bytes ->
                target.writeBytes(bytes)
                preparedFileRef.set(target)
            },
        )

        try {
            controller.loadBytes(byteArrayOf(1, 2, 3), "corrupt.mp3", autoPlay = true)

            val file = preparedFileRef.get()
            assertNotNull(file)
            assertFalse("Temp audio file must be deleted when prepare throws", file!!.exists())
            assertTrue(listAudioCacheFiles(cacheDir).isEmpty())
            assertNull(controller.activeTempFile)
            assertEquals(AudioPlaybackPhase.ERROR, controller.state.value.phase)
            assertTrue(controller.state.value.hasError)
            assertFalse(controller.state.value.playRequested)
        } finally {
            cacheDir.deleteRecursively()
        }
    }

    @Test
    fun writeMediaTempBytes_abortsMidPayloadWhenAbortedFlagTrips() {
        val cacheDir = Files.createTempDirectory("chunked-abort").toFile()
        try {
            val target = createMediaTempFilePath(cacheDir, AUDIO_CACHE_FOLDER, "large.mp3", "audio")
            val payload = ByteArray(200_000) { (it % 127).toByte() }
            val checks = AtomicInteger(0)
            val completed = writeMediaTempBytes(
                target = target,
                bytes = payload,
                isAborted = { checks.incrementAndGet() >= 2 },
            )
            assertFalse("Writer should abort when isAborted flips true between chunks", completed)
            assertTrue("Only first chunk should have been written before abort", target.length() < payload.size)
            target.delete()
        } finally {
            cacheDir.deleteRecursively()
        }
    }
}
