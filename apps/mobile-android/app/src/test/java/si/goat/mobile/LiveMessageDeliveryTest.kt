package si.goat.mobile

import java.util.concurrent.ConcurrentHashMap
import java.io.ByteArrayInputStream
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.runBlocking
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.*
import si.goat.mobile.features.composerattach.QuestionAttachmentKey
import si.goat.mobile.ui.features.thread.ThreadDraftStore

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class LiveMessageDeliveryTest {
    @Test
    fun uploadsBeforeEnqueueAndPreservesRejectedAnswers() = runBlocking {
        val bridge = FakeNativeClientBridge()
        val host = PersistedPairedHost("a", "A", "node", "public", "device", emptyList(), emptyList(), ConnectionRouteKind.PEN_RELAY)
        val workspace = MutableStateFlow(WorkspaceSnapshot(CoreConnectionState.Disconnected, null, "A", 0,
            emptyList(), emptyList(), emptyList(), emptyList()))
        val runtime = LiveGoatCoreClientRuntime(PenChannel.DEV, bridge, workspace,
            MutableStateFlow(PairingState.Ready), ConcurrentHashMap(), ConcurrentHashMap(),
            { host }, { listOf(host) }, ioDispatcher = Dispatchers.Unconfined, clockMs = { 42L })
        bridge.subscribeWake { _, _ -> runtime.scheduleDrain() }
        bridge.emitInboundFrame("a", "s", """{"type":"phone_hello","environmentId":"a"}""")
        var transfers = 0
        var status = 403
        val http = LivePenHttp(PenChannel.DEV, { host }, { PenPhoneIdentityRecord("test", "", "", "test-only") },
            { runtime.resolveAttachedSocket(it)?.socketId }) { request, bytes ->
            transfers++
            assertEquals("/api/attachments/upload/test", request.getString("path"))
            assertEquals("text/plain", request.getJSONObject("headers").getString("Content-Type"))
            assertArrayEquals(byteArrayOf(1, 2, 3), bytes)
            JSONObject().put("status", status).put("body", """{"id":"minted","name":"note.txt","type":"file","mimeType":"text/plain","sizeBytes":3,"blob":{"path":"blobs/minted","sizeBytes":3}}""")
        }
        val uploader = runtime.attachmentUploader({ ByteArrayInputStream(byteArrayOf(1, 2, 3)) }, http)
        val actions = LiveGoatCoreClientActions(runtime, bridge, workspace, runtime.threadFlows, { listOf(host) }, { 42L }, uploader)
        val attachment = ComposerAttachment("picker", "note.txt", AttachmentKind.FILE, "3 B", "content://picker/1", "text/plain", 3)
        bridge.rpcResponder = { rpc ->
            assertEquals("a", rpc.environmentId)
            when (rpc.method) {
                "create_attachment_upload_url" -> {
                    assertEquals("t", JSONObject(rpc.paramsJson).getString("threadId"))
                    true to """{"attachmentUpload":{"relativeUrl":"/api/attachments/upload/test","attachmentId":"minted"}}"""
                }
                else -> true to "{}"
            }
        }
        suspend fun send() = actions.sendMessageWithOptions("a::t", "message", ComposerSelection(), listOf(attachment))
        assertTrue(send() is CoreActionResult.Rejected)
        assertEquals(listOf("create_attachment_upload_url"), bridge.sentRpcs.map { it.method })
        assertEquals(1, transfers)
        assertTrue(bridge.sentRpcs.none { it.method == "send_input" })
        assertTrue(bridge.listOutboxEntries("a").isEmpty())
        status = 200
        assertEquals(CoreActionResult.Accepted, send())
        val payload = bridge.sentRpcs.single { it.method == "send_input" }.paramsJson
        val wire = JSONObject(payload).getJSONArray("attachments").getJSONObject(0)
        assertEquals("minted", wire.getString("id"))
        assertEquals("blobs/minted", wire.getJSONObject("blob").getString("path"))
        assertFalse(payload.contains("picker"))
        assertFalse(payload.contains("/upload/"))

        val store = ThreadDraftStore()
        val key = QuestionAttachmentKey("ask", "q")
        store.mutate("t") { it.copy(draftAskAnswers = mapOf("ask" to "keep"), draftQuestionAttachments = mapOf(key to listOf(attachment))) }
        val reservation = checkNotNull(store.tryReserveAskSubmission("t", "ask", null, "q"))
        val reply = actions.answerInlineAsk("a::t", "ask", reservation.answer, reservation.attachments)
        assertTrue(reply is CoreActionResult.Rejected)
        store.finishAskSubmission("t", reservation, reply == CoreActionResult.Accepted)
        assertEquals("keep", store.get("t").draftAskAnswers["ask"])
        assertEquals(listOf(attachment), store.get("t").draftQuestionAttachments[key])
        assertTrue(bridge.sentRpcs.none { it.method == "resolve_request" })
        runtime.removeAttachedSocket("a")
        assertTrue(send() is CoreActionResult.Unavailable)
        runtime.scope.cancel()
        assertTrue(bridge.listOutboxEntries("a").isEmpty())
    }
}
