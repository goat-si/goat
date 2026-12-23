package si.goat.mobile

import java.io.ByteArrayInputStream
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.auth.PairingState
import si.goat.mobile.core.ffi.LivePenHttp
import si.goat.mobile.core.ffi.NativeOutboxKind
import si.goat.mobile.core.ffi.PenPhoneIdentityRecord
import si.goat.mobile.core.media.attachmentUploader
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.LiveGoatCoreClientActions
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.transport.PersistedPairedHost
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.OutboxMessageItem
import si.goat.mobile.features.threads.OutboxStatus
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadFeedMessage
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.detail.AcceptedRequestIds
import si.goat.mobile.features.threads.detail.ThreadFeedRow
import si.goat.mobile.features.threads.detail.deduplicateStableFeedRowKeys
import si.goat.mobile.features.threads.detail.suppressEchoedOutboxItems

/** Android Beta .26, Part 1: a message with files shows at once, and only once. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], instrumentedPackages = ["si.goat.mobile.beta26send"])
class Beta26FeedSendTest {
    private val photo = ComposerAttachment("picker", "note.txt", AttachmentKind.FILE, "3 B", "content://picker/1", "text/plain", 3)

    /** One computer. Every upload waits until the test lets it through with a status. */
    private inner class Computer {
        val bridge = FakeNativeClientBridge()
        val uploads = CopyOnWriteArrayList<CompletableDeferred<Int>>()
        private val host = PersistedPairedHost("a", "A", "node", "public", "device", emptyList(), emptyList(), ConnectionRouteKind.PEN_RELAY)
        private val workspace = MutableStateFlow(
            WorkspaceSnapshot(CoreConnectionState.Disconnected, null, "A", 0, emptyList(), emptyList(), emptyList(), emptyList()),
        )
        val runtime = LiveGoatCoreClientRuntime(
            penChannel = PenChannel.DEV, onAlertFrame = null, bridge = bridge, workspaceFlow = workspace,
            pairingFlow = MutableStateFlow(PairingState.Ready), threadFlows = ConcurrentHashMap(), streamingDeltaFlows = ConcurrentHashMap(),
            hostLookup = { host }, allHostsProvider = { listOf(host) }, ioDispatcher = Dispatchers.Unconfined, clockMs = { 42L },
        )
        val actions: LiveGoatCoreClientActions

        init {
            bridge.subscribeWake { _, _ -> runtime.scheduleDrain() }
            bridge.emitInboundFrame("a", "s", """{"type":"phone_hello","environmentId":"a"}""")
            bridge.rpcResponder = { rpc ->
                if (rpc.method == "create_attachment_upload_url") {
                    true to """{"attachmentUpload":{"relativeUrl":"/api/attachments/upload/test","attachmentId":"minted"}}"""
                } else true to "{}"
            }
            val http = LivePenHttp(
                PenChannel.DEV, { host }, { PenPhoneIdentityRecord("test", "", "", "test-only") }, { runtime.resolveAttachedSocket(it)?.socketId },
            ) { _, _ ->
                val status = CompletableDeferred<Int>().also(uploads::add).await()
                JSONObject().put("status", status)
                    .put("body", """{"id":"minted","name":"note.txt","type":"file","mimeType":"text/plain","sizeBytes":3,"blob":{"path":"blobs/minted","sizeBytes":3}}""")
            }
            actions = LiveGoatCoreClientActions(
                runtime, bridge, workspace, runtime.threadFlows, { listOf(host) }, { 42L },
                runtime.attachmentUploader({ ByteArrayInputStream(byteArrayOf(1, 2, 3)) }, http),
            )
        }

        suspend fun send(text: String, vararg files: ComposerAttachment, thread: String = "a::t") =
            actions.sendMessageWithOptions(thread, text, ComposerSelection(), files.toList())
        fun sentTexts() = bridge.sentRpcs.filter { it.method == "send_input" }.map { JSONObject(it.paramsJson).optString("text") }

        /** Files are read on another thread. */
        suspend fun upload(): CompletableDeferred<Int> {
            while (uploads.isEmpty()) delay(5)
            return uploads.single()
        }

        fun waiting(thread: String = "a::t") = runtime.threadFlows[thread]?.value?.outbox.orEmpty()
    }

    private fun computer(block: suspend CoroutineScope.(Computer) -> Unit) = runBlocking {
        val computer = Computer()
        try {
            withTimeout(20_000) { block(computer) }
        } finally {
            computer.uploads.forEach { it.complete(500) }
            computer.runtime.scope.cancel()
        }
    }

    @Test
    fun aMessageShowsWhileItsFileStillGoesUp() = computer { computer ->
        val sending = async { computer.send("With a file", photo) }
        val upload = computer.upload()
        val shown = computer.waiting().single()
        assertEquals("With a file", shown.text)
        assertEquals("The file is drawn from this phone", "content://picker/1", shown.attachments.single().uriString)
        assertTrue("Nothing is sent without its file", computer.sentTexts().isEmpty())

        upload.complete(200)
        assertEquals(CoreActionResult.Accepted, sending.await())
        val wire = JSONObject(computer.bridge.sentRpcs.single { it.method == "send_input" }.paramsJson)
        assertEquals("minted", wire.getJSONArray("attachments").getJSONObject(0).getString("id"))
        assertFalse("The path on the phone stays here", "content://" in wire.toString())
        assertTrue(computer.bridge.listOutboxEntries("a").isEmpty())
    }

    @Test
    fun aTextInAnotherThreadDoesNotWaitForTheUpload() = computer { computer ->
        val sending = async { computer.send("Large", photo) }
        val upload = computer.upload()
        assertEquals(CoreActionResult.Accepted, computer.send("Quick", thread = "a::other"))
        assertEquals(listOf("Quick"), computer.sentTexts())
        assertEquals("The file goes up once", 1, computer.uploads.size)
        upload.complete(200)
        sending.await()
        assertEquals(listOf("Quick", "Large"), computer.sentTexts())
    }

    /** A message can find the file of another one in the outbox, for example after the connection came back. */
    @Test
    fun aTextDoesNotWaitForAFileItsOwnRoundPickedUp() = computer { computer ->
        val payload = JSONObject().put("params", JSONObject().put("threadId", "t").put("text", "Large")).put(
            "pendingAttachments",
            JSONArray().put(JSONObject().put("id", "local-1").put("name", "note.txt").put("kind", "FILE").put("mimeType", "text/plain").put("uriString", "content://picker/1")),
        )
        computer.bridge.enqueueOutboxMessage("outbox-large", "crq-large", "a", "t", payload.toString(), 42L, NativeOutboxKind.THREAD_MESSAGE)
        assertEquals(CoreActionResult.Accepted, computer.send("Quick", thread = "a::other"))
        assertEquals(listOf("Quick"), computer.sentTexts())
        computer.upload().complete(200)
        while (computer.sentTexts().size < 2) delay(5)
        assertEquals(listOf("Quick", "Large"), computer.sentTexts())
    }

    @Test
    fun aFailedUploadKeepsTheMessage() = computer { computer ->
        val sending = async { computer.send("Keep me", photo) }
        computer.upload().complete(403)
        assertTrue(sending.await() !is CoreActionResult.Accepted)
        assertTrue(computer.sentTexts().isEmpty())
        assertEquals("Keep me", computer.waiting().single().text)
        assertEquals("content://picker/1", computer.waiting().single().attachments.single().uriString)
    }

    @Test
    fun aMessageRemovedDuringItsUploadIsNotSent() = computer { computer ->
        val sending = async { computer.send("Removed", photo) }
        val upload = computer.upload()
        computer.bridge.ackOutboxDelivered(computer.bridge.listOutboxEntries("a").single().clientRequestId, 42L)
        upload.complete(200)
        sending.await()
        assertTrue(computer.sentTexts().isEmpty())
    }

    @Test
    fun aFileThatIsTooLargeIsRefusedBeforeAnythingIsSaved() = computer { computer ->
        val result = computer.send("Too large", photo.copy(sizeBytes = 10L * 1024 * 1024 * 1024))
        assertTrue(result is CoreActionResult.Rejected)
        assertTrue(computer.bridge.listOutboxEntries("a").isEmpty())
        assertTrue(computer.uploads.isEmpty())
    }

    // ---- The computer's copy of a message takes the place of the waiting one ----

    private fun waiting(id: String, request: String?, text: String, files: List<ComposerAttachment> = emptyList(), status: OutboxStatus = OutboxStatus.SENDING) =
        OutboxMessageItem(id = id, threadId = "a::t", text = text, status = status, attachments = files, clientRequestId = request)

    private fun pendingRow(item: OutboxMessageItem) = ThreadFeedRow.PendingMessage("pending:${item.id}", item, null, canRetry = false, canCancel = false)

    private fun echo(id: String, text: String, request: String? = null, files: List<ComposerAttachment> = emptyList()) = ThreadFeedRow.Message(
        "message:$id",
        ThreadFeedMessage(
            ThreadFeedItem(id, ThreadMessageKind.USER, "You", text, "now", createdAtEpochMs = 1, attachments = files),
            runId = "r1", createdAt = 1,
        ),
        showsAssistantMeta = false,
    ).also {
        if (request != null) AcceptedRequestIds.record(JSONObject().put("type", "input.accepted").put("inputId", id).put("clientRequestId", request))
    }

    @Test
    fun theCopyOfTheSameRequestHidesTheWaitingMessageWhateverItSays() {
        val local = listOf(photo.copy(id = "local-1"))
        val uploaded = listOf(photo.copy(id = "minted", uriString = null))
        val rows = listOf(echo("m1", "Look (edited by the computer)", request = "crq-1", files = uploaded))
        assertTrue(suppressEchoedOutboxItems(rows, listOf(waiting("outbox-1", "crq-1", "Look", local))).isEmpty())
    }

    @Test
    fun theSameWordsOfAnotherRequestStay() {
        val rows = listOf(echo("m1", "ok", request = "crq-1"))
        val second = waiting("outbox-2", "crq-2", "ok")
        assertEquals(listOf(second), suppressEchoedOutboxItems(rows, listOf(second)))
    }

    @Test
    fun aFailedMessageIsNeverHidden() {
        val failed = waiting("outbox-1", "crq-1", "ok", status = OutboxStatus.FAILED)
        assertEquals(listOf(failed), suppressEchoedOutboxItems(listOf(echo("m1", "ok", request = "crq-1")), listOf(failed)))
    }

    @Test
    fun theRowKeepsItsKeyWhenTheCopyArrives() {
        val local = listOf(photo.copy(id = "local-1"))
        val before = deduplicateStableFeedRowKeys(listOf(pendingRow(waiting("outbox-1", "crq-1", "Look", local)))).single().first
        val uploaded = listOf(photo.copy(id = "minted", uriString = null))
        val after = deduplicateStableFeedRowKeys(listOf(echo("m1", "Look", request = "crq-1", files = uploaded))).single().first
        assertEquals(before, after)
        val text = deduplicateStableFeedRowKeys(listOf(pendingRow(waiting("outbox-2", "crq-2", "Hi")))).single().first
        assertEquals(text, deduplicateStableFeedRowKeys(listOf(echo("m2", "Hi", request = "crq-2"))).single().first)
    }
}
