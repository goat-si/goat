package si.goat.mobile

import java.util.concurrent.ConcurrentHashMap
import java.io.ByteArrayInputStream
import java.io.File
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
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.rpc.LiveGoatCoreClientActions
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.ffi.LivePenHttp
import si.goat.mobile.core.auth.PairingState
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.ffi.PenPhoneIdentityRecord
import si.goat.mobile.features.threads.PendingUserInput
import si.goat.mobile.core.transport.PersistedPairedHost
import si.goat.mobile.features.threads.UserInputQuestion
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.media.attachmentUploader
import si.goat.mobile.features.threads.detail.ThreadPendingRequestsState

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class LiveMessageDeliveryTest {
    @Test
    fun aFailedUploadKeepsTheMessageAndPreservesRejectedAnswers() = runBlocking {
        val bridge = FakeNativeClientBridge()
        val host = PersistedPairedHost("a", "A", "node", "public", "device", emptyList(), emptyList(), ConnectionRouteKind.PEN_RELAY)
        val workspace = MutableStateFlow(WorkspaceSnapshot(CoreConnectionState.Disconnected, null, "A", 0,
            emptyList(), emptyList(), emptyList(), emptyList()))
        val runtime = LiveGoatCoreClientRuntime(
            penChannel = PenChannel.DEV,
            onAlertFrame = null,
            bridge = bridge,
            workspaceFlow = workspace,
            pairingFlow = MutableStateFlow(PairingState.Ready),
            threadFlows = ConcurrentHashMap(),
            streamingDeltaFlows = ConcurrentHashMap(),
            hostLookup = { host },
            allHostsProvider = { listOf(host) },
            ioDispatcher = Dispatchers.Unconfined,
            clockMs = { 42L },
        )
        bridge.subscribeWake { _, _ -> runtime.scheduleDrain() }
        bridge.emitInboundFrame("a", "s", """{"type":"phone_hello","environmentId":"a"}""")
        var transfers = 0
        var status = 403
        val http = LivePenHttp(PenChannel.DEV, { host }, { PenPhoneIdentityRecord("test", "", "", "test-only") },
            { runtime.resolveAttachedSocket(it)?.socketId }) { request, _ ->
            transfers++
            assertEquals("/api/attachments/upload/test", request.getString("path"))
            assertEquals("text/plain", request.getJSONObject("headers").getString("Content-Type"))
            assertArrayEquals(byteArrayOf(1, 2, 3), File(request.getString("sourcePath")).readBytes())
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
        val refused = send()
        assertTrue("A message is saved before its file goes up: $refused", refused is CoreActionResult.Rejected)
        assertEquals(listOf("create_attachment_upload_url"), bridge.sentRpcs.map { it.method })
        assertEquals(1, transfers)
        assertTrue(bridge.sentRpcs.none { it.method == "send_input" })
        assertEquals("content://picker/1" in bridge.listOutboxEntries("a").single().payloadJson.replace("\\/", "/"), true)
        bridge.cancelOutboxEntry(bridge.listOutboxEntries("a").single().entryId, 42L)
        status = 200
        assertEquals(CoreActionResult.Accepted, send())
        val payload = bridge.sentRpcs.single { it.method == "send_input" }.paramsJson
        val wire = JSONObject(payload).getJSONArray("attachments").getJSONObject(0)
        assertEquals("minted", wire.getString("id"))
        assertEquals("blobs/minted", wire.getJSONObject("blob").getString("path"))
        assertFalse(payload.contains("picker"))
        assertFalse(payload.contains("/upload/"))

        val requests = ThreadPendingRequestsState()
        val pendingQuestion = PendingUserInput(
            requestId = "ask",
            questions = listOf(
                UserInputQuestion(
                    id = "q",
                    header = "Follow-up",
                    question = "Confirm",
                    options = emptyList(),
                    allowCustomAnswer = true,
                ),
            ),
        )
        requests.changeUserInputCustomAnswer("ask", "q", "keep")
        assertEquals(0, requests.addAttachments(pendingQuestion, "q", listOf(attachment)))
        val version = requests.version("ask")
        val reply = actions.answerInlineAsk(
            threadId = "a::t",
            askId = "ask",
            answer = requests.customAnswer("ask", "q"),
            attachments = requests.attachments("ask", "q"),
        )
        assertTrue(reply is CoreActionResult.Rejected)
        if (reply == CoreActionResult.Accepted) {
            requests.clearIfUnchanged("ask", version)
        }
        assertEquals("keep", requests.customAnswer("ask", "q"))
        assertEquals(listOf(attachment), requests.attachments("ask", "q"))
        assertTrue(bridge.sentRpcs.none { it.method == "resolve_request" })
        runtime.disconnect("a")
        val offlineRes = send()
        assertTrue("Offline send with local attachment queues into outbox for lazy upload on reconnect: $offlineRes", offlineRes is CoreActionResult.QueuedOffline)
        runtime.scope.cancel()
        assertEquals(1, bridge.listOutboxEntries("a").size)
    }
}
