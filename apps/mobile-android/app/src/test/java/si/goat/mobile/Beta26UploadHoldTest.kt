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
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.auth.PairingState
import si.goat.mobile.core.ffi.LivePenHttp
import si.goat.mobile.core.ffi.NativeClientBridge
import si.goat.mobile.core.ffi.NativeOutboxEntryRecord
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
import si.goat.mobile.features.threads.OutboxStatus
import si.goat.mobile.features.threads.detail.isDeliveryUnconfirmed

private const val UNCERTAIN = "socket reconnected before delivery ack"

/**
 * Like the Rust outbox with setHoldUncertainOutboxMessages(true) (outbox_delivery/dispatch.rs, uncertain.rs, snapshot.rs): a claim belongs
 * to a connection and lasts 40 seconds. A message whose claim is lost waits for a person, and so does everything behind it.
 */
private class HoldingBridge(val fake: FakeNativeClientBridge = FakeNativeClientBridge()) : NativeClientBridge by fake {
    private class Claim(val generation: Long, val since: Long)
    private val claims = HashMap<String, Claim>()
    private var known = 0L

    private fun change(entryId: String, update: (NativeOutboxEntryRecord) -> NativeOutboxEntryRecord) {
        val at = fake.outbox.indexOfFirst { it.entryId == entryId }
        if (at >= 0) fake.outbox[at] = update(fake.outbox[at])
    }

    private fun lose(isLost: (Claim) -> Boolean) = claims.filterValues(isLost).keys.toList().forEach { entryId ->
        claims.remove(entryId)
        change(entryId) { it.copy(status = OutboxStatus.QUEUED, lastError = UNCERTAIN) }
    }

    @Synchronized
    override fun takeReadyOutboxEntries(environmentId: String, socketGeneration: Long, nowMs: Long, maxEntries: Int): List<NativeOutboxEntryRecord> {
        check(socketGeneration >= known) { "stale socket_generation $socketGeneration < current $known" }
        known = socketGeneration
        lose { it.generation < known || nowMs - it.since >= 40_000L }
        val ready = fake.outbox.filter { it.environmentId == environmentId }.distinctBy { it.threadId }
            .filter { it.status == OutboxStatus.QUEUED && it.lastError != UNCERTAIN }.take(maxEntries)
        return ready.map { entry ->
            claims[entry.entryId] = Claim(socketGeneration, nowMs)
            entry.copy(status = OutboxStatus.SENDING, lastError = null).also { taken -> change(entry.entryId) { taken } }
        }
    }

    @Synchronized
    override fun onOutboxSocketReconnected(environmentId: String, newSocketGeneration: Long, nowMs: Long): List<NativeOutboxEntryRecord> {
        known = maxOf(known, newSocketGeneration)
        lose { it.generation < known }
        return emptyList()
    }

    @Synchronized
    override fun recordOutboxFailure(clientRequestId: String, socketGeneration: Long, error: String, permanent: Boolean, nowMs: Long) {
        val entry = fake.outbox.firstOrNull { it.clientRequestId == clientRequestId } ?: return
        if (claims[entry.entryId]?.generation != socketGeneration || socketGeneration < known) return
        claims.remove(entry.entryId)
        val text = if (error.endsWith("before delivery ack")) UNCERTAIN else error
        change(entry.entryId) { it.copy(status = if (permanent) OutboxStatus.FAILED else OutboxStatus.QUEUED, lastError = text) }
    }

    @Synchronized
    override fun retryOutboxEntry(entryId: String, nowMs: Long): Boolean {
        val entry = fake.outbox.firstOrNull { it.entryId == entryId } ?: return false
        if (entry.status != OutboxStatus.FAILED && entry.lastError != UNCERTAIN) return false
        change(entryId) { it.copy(status = OutboxStatus.QUEUED, lastError = null) }
        return true
    }

    /** What the core does with its saved outbox when the app starts again. */
    @Synchronized
    fun restart() = lose { true }
}

/** Android Beta .26, Part 1: a message whose file still goes up has not left the phone, so nobody has to ask whether it arrived. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], instrumentedPackages = ["si.goat.mobile.beta26hold"])
class Beta26UploadHoldTest {
    private val photo = ComposerAttachment("picker", "note.txt", AttachmentKind.FILE, "3 B", "content://picker/1", "text/plain", 3)
    private var now = 1_000L

    /** The app from its start to its end. The outbox and what is on disk outlive it. */
    private inner class App(val bridge: HoldingBridge) {
        val uploads = CopyOnWriteArrayList<CompletableDeferred<Int>>()
        private val host = PersistedPairedHost("a", "A", "node", "public", "device", emptyList(), emptyList(), ConnectionRouteKind.PEN_RELAY)
        private val workspace = MutableStateFlow(
            WorkspaceSnapshot(CoreConnectionState.Disconnected, null, "A", 0, emptyList(), emptyList(), emptyList(), emptyList()),
        )
        val runtime = LiveGoatCoreClientRuntime(
            penChannel = PenChannel.DEV, onAlertFrame = null, bridge = bridge, workspaceFlow = workspace,
            pairingFlow = MutableStateFlow(PairingState.Ready), threadFlows = ConcurrentHashMap(), streamingDeltaFlows = ConcurrentHashMap(),
            hostLookup = { host }, allHostsProvider = { listOf(host) }, ioDispatcher = Dispatchers.Unconfined, clockMs = { now },
        )
        val actions: LiveGoatCoreClientActions

        init {
            bridge.subscribeWake { _, _ -> runtime.scheduleDrain() }
            runtime.outboxSync.uploads.attach(RuntimeEnvironment.getApplication())
            val http = LivePenHttp(
                PenChannel.DEV, { host }, { PenPhoneIdentityRecord("test", "", "", "test-only") }, { runtime.resolveAttachedSocket(it)?.socketId },
            ) { _, _ ->
                val status = CompletableDeferred<Int>().also(uploads::add).await()
                JSONObject().put("status", status)
                    .put("body", """{"id":"minted","name":"note.txt","type":"file","mimeType":"text/plain","sizeBytes":3,"blob":{"path":"blobs/minted","sizeBytes":3}}""")
            }
            actions = LiveGoatCoreClientActions(
                runtime, bridge, workspace, runtime.threadFlows, { listOf(host) }, { now },
                runtime.attachmentUploader({ ByteArrayInputStream(byteArrayOf(1, 2, 3)) }, http),
            )
        }

        /** What a new connection does: its number is higher, the outbox hears of it, and then everything ready goes. */
        suspend fun connect(epoch: Long) {
            val socket = LiveGoatCoreClientRuntime.AttachedSocket("a", "s$epoch", epoch)
            runtime.attachedSockets["a"] = socket
            bridge.onOutboxSocketReconnected("a", runtime.monotonicOutboxGeneration("a", epoch), now)
            runtime.outboxSync.dispatchReadyOutbox(socket, null, null)
        }

        suspend fun send(text: String, vararg files: ComposerAttachment, thread: String = "a::t") =
            actions.sendMessageWithOptions(thread, text, ComposerSelection(), files.toList())

        suspend fun upload(number: Int = 1): CompletableDeferred<Int> {
            while (uploads.size < number) delay(5)
            return uploads[number - 1]
        }

        fun sent() = bridge.fake.sentRpcs.filter { it.method == "send_input" }.map { JSONObject(it.paramsJson).optString("text") }
        suspend fun awaitSent(count: Int) { while (sent().size < count) delay(5) }
        fun waiting() = bridge.listOutboxEntries("a").single()
        fun end() {
            runtime.scope.cancel()
            uploads.forEach { it.complete(500) }
        }
    }

    private fun answers(bridge: HoldingBridge) {
        bridge.fake.rpcResponder = { rpc ->
            when (rpc.method) {
                "create_attachment_upload_url" -> true to """{"attachmentUpload":{"relativeUrl":"/api/attachments/upload/test","attachmentId":"minted"}}"""
                else -> true to "{}"
            }
        }
    }

    private fun app(block: suspend CoroutineScope.(App) -> Unit) = runBlocking {
        val app = App(HoldingBridge().also { answers(it) })
        try {
            withTimeout(20_000) {
                app.connect(1)
                block(app)
            }
        } finally {
            app.end()
        }
    }

    @Test
    fun aNewConnectionUploadsAgainAndSends() = app { app ->
        val sending = async { app.send("With a file", photo) }
        val first = app.upload()
        val request = app.waiting().clientRequestId
        val connecting = async { app.connect(2) }
        app.upload(2).complete(200)
        connecting.await()
        app.awaitSent(1)
        first.complete(200)
        sending.await()
        assertEquals("Once, although both uploads came to an end", listOf("With a file"), app.sent())
        assertEquals("The computer can tell it is the same message", request, app.bridge.fake.sentRpcs.single { it.method == "send_input" }.clientRequestId)
        assertTrue(app.bridge.listOutboxEntries("a").isEmpty())
    }

    @Test
    fun theOldUploadMayEndFirst() = app { app ->
        val sending = async { app.send("With a file", photo) }
        app.upload()
        // The connection is new already, and the outbox has not heard of it yet.
        app.runtime.attachedSockets["a"] = LiveGoatCoreClientRuntime.AttachedSocket("a", "s2", 2)
        app.uploads.single().complete(200)
        sending.await()
        assertTrue("Nothing goes to a connection that did not take the file", app.sent().isEmpty())
        val connecting = async { app.connect(2) }
        app.upload(2).complete(200)
        connecting.await()
        app.awaitSent(1)
        assertEquals(listOf("With a file"), app.sent())
    }

    @Test
    fun aRestartDuringTheUploadSendsIt() = app { before ->
        async { before.send("With a file", photo) }
        before.upload()
        before.end()
        val bridge = before.bridge.apply { restart() }
        assertEquals("The core cannot know better", UNCERTAIN, bridge.listOutboxEntries("a").single().lastError)

        val after = App(bridge)
        after.runtime.refreshOutboxSnapshots()
        assertNull("Offline too, nobody is asked whether it arrived", after.waiting().lastError)
        val connecting = async { after.connect(2) }
        after.upload().complete(200)
        connecting.await()
        after.awaitSent(1)
        assertEquals(listOf("With a file"), after.sent())
        after.end()
    }

    @Test
    fun aSlowUploadKeepsItsClaim() = app { app ->
        val sending = async { app.send("Slow", photo) }
        val upload = app.upload()
        now += 60_000L
        assertEquals(CoreActionResult.Accepted, app.send("Quick", thread = "a::other"))
        assertEquals("Still on its way", OutboxStatus.SENDING, app.waiting().status)
        assertNull(app.waiting().lastError)
        assertEquals("The file goes up once", 1, app.uploads.size)
        upload.complete(200)
        assertEquals(CoreActionResult.Accepted, sending.await())
        assertEquals(listOf("Quick", "Slow"), app.sent())
    }

    @Test
    fun aSlowUploadThatFailsSaysSo() = app { app ->
        val sending = async { app.send("Slow", photo) }
        val upload = app.upload()
        now += 60_000L
        app.send("Quick", thread = "a::other")
        upload.complete(403)
        sending.await()
        assertEquals(OutboxStatus.FAILED, app.waiting().status)
        assertTrue("${app.waiting().lastError}", app.waiting().lastError.orEmpty().startsWith("Attachment upload failed"))
    }

    /** Both are claimed at once, and the text waits for its answer when Android ends the app. */
    @Test
    fun aPhotoClaimedTogetherWithATextIsSentAfterARestart() = app { before ->
        before.runtime.attachedSockets.remove("a")
        before.send("Text", thread = "a::other")
        before.send("With a file", photo)
        before.bridge.fake.rpcResponder = null
        async { before.connect(2) }
        before.awaitSent(1)
        before.end()
        val after = App(before.bridge.apply { restart() })
        after.runtime.refreshOutboxSnapshots()
        val errors = after.bridge.listOutboxEntries("a").associate { it.threadId to it.lastError }
        assertEquals("The text may have arrived, the photo never left", mapOf("other" to UNCERTAIN, "t" to null), errors)
        after.end()
    }

    @Test
    fun aRoundEndsWhenANewerConnectionIsThere() = app { app ->
        async { app.send("With a file", photo) }
        app.upload()
        app.bridge.fake.rpcResponder = null
        app.bridge.enqueueOutboxMessage("outbox-text", "crq-text", "a", "other", """{"threadId":"other","text":"Text"}""", now, NativeOutboxKind.THREAD_MESSAGE)
        val old = requireNotNull(app.runtime.attachedSockets["a"])
        val round = async { runCatching { app.runtime.outboxSync.dispatchReadyOutbox(old, null, null) } }
        app.awaitSent(1)
        app.runtime.attachedSockets["a"] = LiveGoatCoreClientRuntime.AttachedSocket("a", "s2", 2)
        app.bridge.onOutboxSocketReconnected("a", 2, now)
        app.runtime.rpc.failPendingRpcsForEnvironment("a", "The connection was replaced")
        assertNull("The core refuses a claim of the old connection", round.await().exceptionOrNull())
    }

    /** The other side of it: once the message itself left, only an answer or a person may send it again. */
    @Test
    fun aMessageThatLeftIsStillHeld() = app { app ->
        val sending = async { app.send("Left already", photo) }
        val upload = app.upload()
        app.bridge.fake.rpcResponder = null
        upload.complete(200)
        app.awaitSent(1)
        app.runtime.rpc.failPendingRpcsForEnvironment("a", "The connection broke while the computer worked on it")
        sending.await()
        answers(app.bridge)
        assertEquals(1, app.sent().size)
        assertEquals(UNCERTAIN, app.waiting().lastError)
        app.connect(2)
        assertEquals("Not by itself", 1, app.sent().size)
        assertTrue(isDeliveryUnconfirmed(app.waiting().lastError))
        assertEquals("Nor is its file sent again", 1, app.uploads.size)

        val again = App(app.bridge)
        again.runtime.refreshOutboxSnapshots()
        assertTrue("Also after a restart", isDeliveryUnconfirmed(again.waiting().lastError))
        again.end()
    }
}
