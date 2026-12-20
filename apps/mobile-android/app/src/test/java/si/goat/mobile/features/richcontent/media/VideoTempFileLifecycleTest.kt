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
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicReference

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class VideoTempFileLifecycleTest {
    // Compose state written here posts to the main looper once Compose's snapshot observer runs. Run it
    // before Robolectric's reset drops it and leaves Compose's main dispatcher stuck for later classes.
    @org.junit.After
    fun drainMainLooper() {
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(16))
    }


    private fun listVideoCacheFiles(cacheDir: File): List<File> =
        File(cacheDir, VIDEO_CACHE_FOLDER).listFiles()?.toList().orEmpty()

    @Test
    fun releaseDuringWrite_deletesTempFileNeverProbesAndNeverPublishesPlaying() {
        val cacheDir = Files.createTempDirectory("video-release-write").toFile()
        val enteredWrite = CountDownLatch(1)
        val releaseDone = CountDownLatch(1)
        val writtenFileRef = AtomicReference<File?>(null)
        val probeCount = AtomicInteger(0)
        val workerError = AtomicReference<Throwable?>(null)

        val controller = InlineVideoController(
            cacheDir = cacheDir,
            fileWriter = { target, bytes ->
                target.writeBytes(bytes)
                writtenFileRef.set(target)
                enteredWrite.countDown()
                assertTrue("Timed out waiting for release", releaseDone.await(5, TimeUnit.SECONDS))
            },
            aspectRatioProber = {
                probeCount.incrementAndGet()
                1.0f
            },
        )

        try {
            controller.markLoading()
            val worker = Thread {
                try {
                    controller.onBytesLoaded(byteArrayOf(0, 0, 0, 24), "clip.mp4")
                } catch (t: Throwable) {
                    workerError.set(t)
                }
            }
            worker.start()

            assertTrue("Worker did not enter video fileWriter", enteredWrite.await(5, TimeUnit.SECONDS))
            controller.release()
            releaseDone.countDown()
            worker.join(5_000)

            assertFalse("Worker thread did not finish", worker.isAlive)
            assertNull("Worker threw: ${workerError.get()}", workerError.get())

            val writtenFile = writtenFileRef.get()
            assertNotNull(writtenFile)
            assertFalse("Temp video file must be deleted after release during write", writtenFile!!.exists())
            assertTrue(
                "No orphaned files may remain in video cache folder",
                listVideoCacheFiles(cacheDir).isEmpty(),
            )
            assertEquals("Aspect ratio probe must not run after release", 0, probeCount.get())
            assertEquals(InlineVideoPhase.POSTER, controller.state.value.phase)
            assertNull(controller.state.value.videoFile)
        } finally {
            cacheDir.deleteRecursively()
        }
    }

    @Test
    fun releaseDuringProbe_deletesTempFileAndNeverPublishesPlaying() {
        val cacheDir = Files.createTempDirectory("video-release-probe").toFile()
        val enteredProbe = CountDownLatch(1)
        val releaseDone = CountDownLatch(1)
        val probedFileRef = AtomicReference<File?>(null)
        val workerError = AtomicReference<Throwable?>(null)

        val controller = InlineVideoController(
            cacheDir = cacheDir,
            aspectRatioProber = { file ->
                probedFileRef.set(file)
                enteredProbe.countDown()
                assertTrue("Timed out waiting for release", releaseDone.await(5, TimeUnit.SECONDS))
                1.0f
            },
        )

        try {
            controller.markLoading()
            val worker = Thread {
                try {
                    controller.onBytesLoaded(byteArrayOf(0, 0, 0, 24), "clip.mp4")
                } catch (t: Throwable) {
                    workerError.set(t)
                }
            }
            worker.start()

            assertTrue("Worker did not enter probe", enteredProbe.await(5, TimeUnit.SECONDS))
            controller.release()
            releaseDone.countDown()
            worker.join(5_000)

            assertFalse("Worker thread did not finish", worker.isAlive)
            assertNull("Worker threw: ${workerError.get()}", workerError.get())

            val probedFile = probedFileRef.get()
            assertNotNull(probedFile)
            assertFalse("Temp video file must be deleted after release during probe", probedFile!!.exists())
            assertTrue(
                "No orphaned files may remain in video cache folder",
                listVideoCacheFiles(cacheDir).isEmpty(),
            )
            assertEquals(InlineVideoPhase.POSTER, controller.state.value.phase)
            assertNull(controller.state.value.videoFile)
        } finally {
            cacheDir.deleteRecursively()
        }
    }

    @Test
    fun failingWrite_deletesPartialFileAndTransitionsToError() {
        val cacheDir = Files.createTempDirectory("video-failing-write").toFile()
        val partialFileRef = AtomicReference<File?>(null)
        val probeCount = AtomicInteger(0)

        val controller = InlineVideoController(
            cacheDir = cacheDir,
            fileWriter = { target, _ ->
                target.writeBytes(byteArrayOf(0x00, 0x01))
                partialFileRef.set(target)
                throw IOException("simulated disk full")
            },
            aspectRatioProber = {
                probeCount.incrementAndGet()
                1.0f
            },
        )

        try {
            controller.markLoading()
            controller.onBytesLoaded(byteArrayOf(1, 2, 3, 4), "broken.mp4")

            val partialFile = partialFileRef.get()
            assertNotNull(partialFile)
            assertFalse("Partial video file must be deleted on write failure", partialFile!!.exists())
            assertTrue(
                "No partial files may remain in video cache folder",
                listVideoCacheFiles(cacheDir).isEmpty(),
            )
            assertEquals(0, probeCount.get())
            assertEquals(InlineVideoPhase.ERROR, controller.state.value.phase)
            assertNull(controller.state.value.videoFile)
        } finally {
            cacheDir.deleteRecursively()
        }
    }

    @Test
    fun cancelledWriteAndProbe_deleteTempFilesAndRethrowCancellation() {
        val cacheDir = Files.createTempDirectory("video-cancelled").toFile()
        val writePartialRef = AtomicReference<File?>(null)
        val probeFileRef = AtomicReference<File?>(null)

        try {
            val writeCancelController = InlineVideoController(
                cacheDir = cacheDir,
                fileWriter = { target, _ ->
                    target.writeBytes(byteArrayOf(9, 8))
                    writePartialRef.set(target)
                    throw CancellationException("write cancelled")
                },
            )
            try {
                writeCancelController.onBytesLoaded(byteArrayOf(9, 8, 7), "cancel-write.mp4")
                fail("Expected CancellationException during video write")
            } catch (_: CancellationException) {
                // Expected.
            }
            assertFalse(writePartialRef.get()!!.exists())
            assertTrue(listVideoCacheFiles(cacheDir).isEmpty())

            val probeCancelController = InlineVideoController(
                cacheDir = cacheDir,
                aspectRatioProber = { file ->
                    probeFileRef.set(file)
                    throw CancellationException("probe cancelled")
                },
            )
            try {
                probeCancelController.onBytesLoaded(byteArrayOf(1, 2, 3), "cancel-probe.mp4")
                fail("Expected CancellationException during video probe")
            } catch (_: CancellationException) {
                // Expected.
            }
            assertFalse(probeFileRef.get()!!.exists())
            assertTrue(listVideoCacheFiles(cacheDir).isEmpty())
            assertNull(probeCancelController.state.value.videoFile)
        } finally {
            cacheDir.deleteRecursively()
        }
    }

    @Test
    fun supersededLoadDuringProbe_deletesStaleFileAndKeepsLatest() {
        val cacheDir = Files.createTempDirectory("video-superseded-probe").toFile()
        val firstEnteredProbe = CountDownLatch(1)
        val secondFinished = CountDownLatch(1)
        val probeCalls = AtomicInteger(0)
        val firstFileRef = AtomicReference<File?>(null)
        val workerError = AtomicReference<Throwable?>(null)

        val controller = InlineVideoController(
            cacheDir = cacheDir,
            aspectRatioProber = { file ->
                if (probeCalls.incrementAndGet() == 1) {
                    firstFileRef.set(file)
                    firstEnteredProbe.countDown()
                    assertTrue("Timed out waiting for second video load", secondFinished.await(5, TimeUnit.SECONDS))
                    0.75f
                } else {
                    1.5f
                }
            },
        )

        try {
            val worker = Thread {
                try {
                    controller.onBytesLoaded(byteArrayOf(1, 1, 1), "first.mp4")
                } catch (t: Throwable) {
                    workerError.set(t)
                }
            }
            worker.start()
            assertTrue(firstEnteredProbe.await(5, TimeUnit.SECONDS))

            controller.onBytesLoaded(byteArrayOf(2, 2, 2), "second.mp4")
            val secondFile = controller.state.value.videoFile
            assertNotNull(secondFile)
            secondFinished.countDown()
            worker.join(5_000)

            assertFalse(worker.isAlive)
            assertNull(workerError.get())
            assertFalse("Superseded first video file must be deleted", firstFileRef.get()!!.exists())
            assertTrue("Latest video file must remain active", secondFile!!.exists())
            assertEquals(secondFile, controller.state.value.videoFile)
            assertEquals(InlineVideoPhase.PLAYING, controller.state.value.phase)
            assertEquals(1.5f, controller.state.value.aspectRatio, 0.0001f)

            controller.release()
            assertTrue(listVideoCacheFiles(cacheDir).isEmpty())
        } finally {
            cacheDir.deleteRecursively()
        }
    }
}
