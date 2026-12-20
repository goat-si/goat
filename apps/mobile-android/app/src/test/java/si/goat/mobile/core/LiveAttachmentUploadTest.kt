package si.goat.mobile.core

import java.io.ByteArrayInputStream
import kotlinx.coroutines.runBlocking
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.core.media.LiveAttachmentUpload

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class LiveAttachmentUploadTest {
    private val draft = ComposerAttachment("local", "note.txt", AttachmentKind.FILE, "3 B", "content://picker/1", "text/plain", 3)
    private val signed = JSONObject().put("attachmentId", "a1").put("relativeUrl", "/api/attachments/upload/token")
    private val body = """{"type":"file","id":"a1","name":"note.txt","mimeType":"text/plain","sizeBytes":3,"blob":{"path":"blobs/a1","sizeBytes":3}}"""

    @Test fun uploadsBytesAndReturnsHostAttachment() = runBlocking {
        val client = LiveAttachmentUpload({ ByteArrayInputStream(byteArrayOf(1, 2, 3)) }, { env, thread, request ->
            assertEquals("env", env); assertEquals("thread", thread); assertEquals(3, request.getInt("sizeBytes")); signed
        }, { env, path, mime, bytes ->
            assertEquals("env", env); assertEquals("/api/attachments/upload/token", path); assertEquals("text/plain", mime)
            assertArrayEquals(byteArrayOf(1, 2, 3), bytes)
            LiveAttachmentUpload.HttpResult(200, body)
        })
        assertEquals("a1", client.upload("env", "thread", draft).getString("id"))
    }

    @Test fun rejectsUntrustedPathAndNeverUploads() = runBlocking {
        var called = false
        val client = LiveAttachmentUpload({ ByteArrayInputStream(byteArrayOf(1)) }, { _, _, _ ->
            JSONObject().put("attachmentId", "a1").put("relativeUrl", "//evil/secret")
        }, { _, _, _, _ -> called = true; LiveAttachmentUpload.HttpResult(200, body) })
        try { client.upload("env", "thread", draft); fail() } catch (e: IllegalStateException) { assertEquals("Attachment upload failed.", e.message) }
        assertFalse(called)
    }

    @Test fun rejectsHttpFailureWithoutLeakingResponse() = runBlocking {
        val client = LiveAttachmentUpload({ ByteArrayInputStream(byteArrayOf(1)) }, { _, _, _ -> signed }, { _, _, _, _ -> LiveAttachmentUpload.HttpResult(500, "secret") })
        try { client.upload("env", "thread", draft); fail() } catch (e: IllegalStateException) { assertEquals("Attachment upload failed.", e.message) }
    }
    @Test fun rejectsEmptyContentBeforeSigning() = runBlocking {
        var signedCalled = false
        val client = LiveAttachmentUpload({ ByteArrayInputStream(byteArrayOf()) }, { _, _, _ -> signedCalled = true; signed }, { _, _, _, _ -> LiveAttachmentUpload.HttpResult(200, body) })
        try { client.upload("env", "thread", draft); fail() } catch (e: IllegalStateException) { assertEquals("Attachment upload failed.", e.message) }
        assertFalse(signedCalled)
    }

    @Test fun rejectsMismatchedHostAttachment() = runBlocking {
        val client = LiveAttachmentUpload({ ByteArrayInputStream(byteArrayOf(1, 2, 3)) }, { _, _, _ -> signed }, { _, _, _, _ -> LiveAttachmentUpload.HttpResult(200, body.replace("a1", "wrong")) })
        try { client.upload("env", "thread", draft); fail() } catch (e: IllegalStateException) { assertEquals("Attachment upload failed.", e.message) }
    }

}
