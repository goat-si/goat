package si.goat.mobile.features.newtask

import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Folder
import androidx.compose.material.icons.outlined.Photo
import androidx.compose.material.icons.outlined.PhotoCamera
import androidx.compose.material.icons.outlined.PhotoLibrary
import androidx.compose.material.icons.rounded.Repeat
import kotlinx.coroutines.test.TestScope
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.threads.attach.ComposerAttachmentMenuActionId
import si.goat.mobile.features.threads.attach.menuIconFor
import si.goat.mobile.features.threads.newtask.NEW_TASK_MAX_ATTACHMENTS
import si.goat.mobile.features.threads.newtask.NewTaskDraftController
import si.goat.mobile.features.threads.newtask.NewTaskFlowStore
import si.goat.mobile.features.threads.newtask.ellipsizeMiddleToWidth

/** Focused unit tests for A9 RN 1:1 visual/control parity helpers and composer plus menu icons. */
class NewTaskVisualParityTest {
    @Test
    fun ellipsizeMiddleToWidthKeepsTextThatFits() {
        val text = "Demo Mac · ~/goat-mobile-demo"
        assertEquals(text, ellipsizeMiddleToWidth(text, maxWidthPx = 400) { it.length * 10 })
    }

    @Test
    fun ellipsizeMiddleToWidthPreservesMachinePrefixAndRepoSuffix() {
        val text = "Demo Mac · ~/.cache/goat2/devbuild/goat-mobile-demo"
        val shortened = ellipsizeMiddleToWidth(text, maxWidthPx = 300) { it.length * 10 }
        assertTrue("Expected shortened text to fit width: $shortened", shortened.length <= 30)
        assertTrue("Expected middle ellipsis: $shortened", "..." in shortened)
        assertTrue("Expected machine prefix preserved: $shortened", shortened.startsWith("Demo Mac"))
        assertTrue("Expected repo suffix preserved: $shortened", shortened.endsWith("mobile-demo"))
    }

    @Test
    fun ellipsizeMiddleToWidthHandlesTinyWidthsSafely() {
        assertEquals("...", ellipsizeMiddleToWidth("Demo Mac · ~/very/long/path", maxWidthPx = 10) { it.length * 10 })
        assertEquals("abc", ellipsizeMiddleToWidth("abc", maxWidthPx = 10) { it.length * 10 })
    }

    @Test
    fun addAttachmentsReturnsRejectedOverflowCountAndNormalizesIds() {
        val store = NewTaskFlowStore()
        val controller = NewTaskDraftController(PreviewGoatCoreClient(), store, TestScope())
        val first = ComposerAttachment("att-1", "photo.png", AttachmentKind.IMAGE, "120 KB")
        val dup = ComposerAttachment("att-1", "photo2.png", AttachmentKind.IMAGE, "90 KB")
        val second = ComposerAttachment("att-2", "notes.txt", AttachmentKind.FILE, "4 KB")

        assertEquals(0, controller.addAttachments("draft-1", listOf(first, dup, second)))
        val stored = store.get("draft-1").attachments
        assertEquals(3, stored.size)
        assertEquals(3, stored.map { it.id }.toSet().size)

        val overflow = (1..120).map { idx ->
            ComposerAttachment("bulk-$idx", "f$idx.txt", AttachmentKind.FILE, "1 KB")
        }
        assertEquals(120 - (NEW_TASK_MAX_ATTACHMENTS - 3), controller.addAttachments("draft-1", overflow))
        assertEquals(NEW_TASK_MAX_ATTACHMENTS, store.get("draft-1").attachments.size)
        assertEquals(1, controller.addAttachments("draft-1", listOf(ComposerAttachment("extra", "x.txt", AttachmentKind.FILE, "1 KB"))))
    }

    @Test
    fun composerPlusMenuIconsMatchRnMapping() {
        assertEquals(Icons.Outlined.Photo, menuIconFor(ComposerAttachmentMenuActionId.PHOTOS))
        assertEquals(Icons.Outlined.PhotoCamera, menuIconFor(ComposerAttachmentMenuActionId.CAMERA))
        assertEquals(Icons.Outlined.Folder, menuIconFor(ComposerAttachmentMenuActionId.FILES))
        assertEquals(Icons.Outlined.PhotoLibrary, menuIconFor(ComposerAttachmentMenuActionId.MEDIA_STUDIO))
        assertEquals(Icons.Rounded.Repeat, menuIconFor(ComposerAttachmentMenuActionId.PERSISTENCE))
    }
}
