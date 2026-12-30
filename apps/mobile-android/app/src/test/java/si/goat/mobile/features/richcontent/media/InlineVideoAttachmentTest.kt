package si.goat.mobile.features.richcontent.media

import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.media.MessageAttachmentRef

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
}
