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
import si.goat.mobile.core.media.MessageAttachmentRef
import java.nio.file.Files

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class InlineVideoAttachmentTest {
    // Compose state written here posts to the main looper once Compose's snapshot observer runs. Run it
    // before Robolectric's reset drops it and leaves Compose's main dispatcher stuck for later classes.
    @org.junit.After
    fun drainMainLooper() {
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(16))
    }


    @Test
    fun clampVideoAspectRatio_andMaxWidth_matchRnBounds() {
        assertEquals(16f / 9f, clampVideoAspectRatio(null), 0.0001f)
        assertEquals(16f / 9f, clampVideoAspectRatio(0f), 0.0001f)
        assertEquals(16f / 9f, clampVideoAspectRatio(Float.NaN), 0.0001f)
        assertEquals(9f / 16f, clampVideoAspectRatio(0.2f), 0.0001f)
        assertEquals(16f / 9f, clampVideoAspectRatio(3.0f), 0.0001f)
        assertEquals(1.0f, clampVideoAspectRatio(1.0f), 0.0001f)

        assertEquals(480, resolveInlineVideoMaxWidth(16f / 9f))
        assertEquals(360, resolveInlineVideoMaxWidth(1.0f))
        assertEquals(203, resolveInlineVideoMaxWidth(9f / 16f))
    }

    @Test
    fun classifyMessageAttachmentRow_routesAudioVideoUnknownAndFileRows() {
        assertEquals(
            MessageAttachmentRowKind.INLINE_AUDIO,
            classifyMessageAttachmentRow(MessageAttachmentRef("a1", "memo.m4a", "audio/mp4", 1024L)),
        )
        assertEquals(
            MessageAttachmentRowKind.INLINE_VIDEO,
            classifyMessageAttachmentRow(MessageAttachmentRef("v1", "demo.mp4", "video/mp4", 4096L)),
        )
        assertEquals(
            MessageAttachmentRowKind.FILE_ROW,
            classifyMessageAttachmentRow(MessageAttachmentRef("f1", "index.ts", "video/mp2t", 512L)),
        )
        assertEquals(
            MessageAttachmentRowKind.FILE_ROW,
            classifyMessageAttachmentRow(MessageAttachmentRef("f2", "report.pdf", "application/pdf", 2048L)),
        )
        assertEquals(
            MessageAttachmentRowKind.UNKNOWN,
            classifyMessageAttachmentRow(MessageAttachmentRef("", "mystery", "", 0L)),
        )
    }

    @Test
    fun inlineVideoController_transitionsAndDeletesTempFileOnDispose() {
        val cacheDir = Files.createTempDirectory("inline-video-test").toFile()
        val controller = InlineVideoController(cacheDir)
        try {
            assertEquals(InlineVideoPhase.POSTER, controller.state.value.phase)

            controller.markLoading()
            assertEquals(InlineVideoPhase.LOADING, controller.state.value.phase)

            controller.onBytesLoaded(
                bytes = byteArrayOf(0x00, 0x00, 0x00, 0x18),
                fileName = "clip.mp4",
                probedAspectRatio = 0.75f,
            )
            assertEquals(InlineVideoPhase.PLAYING, controller.state.value.phase)
            assertEquals(0.75f, controller.state.value.aspectRatio, 0.0001f)
            val file = controller.state.value.videoFile
            assertNotNull(file)
            assertTrue(file!!.isFile)

            // Error deletes the temp file and enters ERROR.
            controller.markError()
            assertEquals(InlineVideoPhase.ERROR, controller.state.value.phase)
            assertNull(controller.state.value.videoFile)
            assertFalse(file.exists())

            // Reload and release deletes the newly written temp file.
            controller.onBytesLoaded(byteArrayOf(1, 2, 3), "clip.mp4", probedAspectRatio = 4.0f)
            val secondFile = controller.state.value.videoFile
            assertNotNull(secondFile)
            assertEquals(16f / 9f, controller.state.value.aspectRatio, 0.0001f)

            controller.release()
            assertFalse("Temp video file must be deleted on dispose", secondFile!!.exists())
            assertNull(controller.state.value.videoFile)
        } finally {
            cacheDir.deleteRecursively()
        }
    }
}
