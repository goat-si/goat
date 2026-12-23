package si.goat.mobile

import android.net.Uri
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.storage.CutoverPairedMachineRecord
import si.goat.mobile.core.storage.CutoverPairedMachineStore
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ChatApprovalBinding
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.LiveThreadModels
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.detail.PICKER_RUNTIME_MODES
import si.goat.mobile.features.threads.detail.ThreadControlCoordinator
import si.goat.mobile.features.threads.detail.ThreadRequestWireParser
import si.goat.mobile.features.threads.detail.ThreadUiState
import si.goat.mobile.features.threads.detail.composerChipAccessibilityLabel
import si.goat.mobile.features.threads.detail.composerChipIndicators
import si.goat.mobile.features.threads.detail.composerPlaceholderText
import si.goat.mobile.features.usage.LiveGoatCoreClientUsageAndCatalog
import java.io.ByteArrayInputStream
import java.util.Locale
import java.util.concurrent.ConcurrentHashMap

/**
 * Red-first regression suite for Android Beta .19 P0 Lane AND-19A:
 * S1-P0-7, S1-P0-8, S1-P0-9, S1-P0-10, S2-P0-1, S1-P1-11, S1-P1-12, S1-P1-13, S2-P1-6, S2-P1-14.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = android.app.Application::class)
class Beta19ComposerQueueOutboxTest {

    private lateinit var originalLocale: Locale

    @Before
    fun captureLocale() {
        originalLocale = Locale.getDefault()
        Locale.setDefault(Locale.US)
    }

    @After
    fun restoreLocale() {
        Locale.setDefault(originalLocale)
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper())
            .idleFor(java.time.Duration.ofMillis(16))
    }

    private class InMemorySecretStore : SecureSecretStore {
        private val data = LinkedHashMap<String, String>()
        override fun contains(key: String) = key in data
        override fun getString(key: String) = data[key]
        override fun putString(key: String, value: String): Boolean {
            data[key] = value
            return true
        }
        override fun remove(key: String) = data.remove(key) != null
    }

    private fun attachHubClient(
        bridge: FakeNativeClientBridge,
        dispatcher: kotlinx.coroutines.CoroutineDispatcher,
        clientBridge: si.goat.mobile.core.ffi.NativeClientBridge = bridge,
        penHttpExecute: (suspend (JSONObject, ByteArray?) -> JSONObject)? = null,
        openAttachmentStream: ((Uri) -> java.io.InputStream?)? = null,
    ): Pair<LiveGoatCoreClient, String> {
        val store = InMemorySecretStore()
        CutoverPairedMachineStore(store).savePairedMachines(
            listOf(
                CutoverPairedMachineRecord(
                    environmentId = HUB_ENV,
                    label = "Mac Studio",
                    nodeId = "pennode".padEnd(26, 'a'),
                    remoteNoisePubB64 = "a".repeat(43),
                    deviceId = "dev-$HUB_ENV",
                    relays = listOf("wss://relay.example.com"),
                    direct = emptyList(),
                    routeKind = ConnectionRouteKind.PEN_RELAY,
                    phoneKeyRef = null,
                ),
            ),
        )
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV,
            bridge = clientBridge,
            secretStore = store,
            ioDispatcher = dispatcher,
            penHttpExecute = penHttpExecute,
            openAttachmentStream = openAttachmentStream,
        )
        val socketId = bridge.openedManagedSockets.lastOrNull { it.first == HUB_ENV }?.second?.socketId
            ?: "pen-$HUB_ENV-1"
        bridge.emitChange(
            NativeClientChange(
                revision = 1L,
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = HUB_ENV,
                socketId = socketId,
                attachmentEpoch = 1L,
                connected = true,
            ),
        )
        bridge.emitInboundFrame(
            HUB_ENV,
            socketId,
            JSONObject()
                .put("type", "phone_hello")
                .put("environmentId", HUB_ENV)
                .put("label", "Mac Studio")
                .toString(),
        )
        return client to socketId
    }

    // ---- S1-P0-7: Composer runtimeMode picker canonical modes, wire emission, and parsing ----

    @Test
    fun s1_p0_7_runtimeModePickerCanonicalAndEmitsAndParsesWithoutSnapBack() {
        assertFalse("Invalid 'Read only' must not be offered in PICKER_RUNTIME_MODES", "Read only" in PICKER_RUNTIME_MODES)
        assertTrue("Full access" in PICKER_RUNTIME_MODES)
        assertTrue("Supervised" in PICKER_RUNTIME_MODES)
        assertTrue("Auto-accept edits" in PICKER_RUNTIME_MODES)
        assertTrue("Auto" in PICKER_RUNTIME_MODES)

        val catalog = LiveGoatCoreClientUsageAndCatalog { 1_000L }
        catalog.handleProvidersFrame(
            HUB_ENV,
            JSONObject().put(
                "providers",
                JSONArray().put(
                    JSONObject()
                        .put("instanceId", "codex")
                        .put("driver", "codex")
                        .put("models", JSONArray().put(JSONObject().put("slug", "gpt-5.4").put("name", "GPT-5.4"))),
                ),
            ),
        )
        val current = ComposerSelection(
            modelId = "gpt-5.4",
            modelLabel = "GPT-5.4",
            providerInstanceId = "codex",
            runtimeMode = "Full access",
        )
        val next = current.copy(runtimeMode = "Supervised")
        val params = catalog.buildChangeThreadParams(HUB_ENV, "thr-1", next, current)
        assertNotNull(params)
        assertEquals("approval-required", params!!.optString("runtimeMode"))

        val flows = ConcurrentHashMap<String, MutableStateFlow<ThreadDetailSnapshot?>>()
        val models = LiveThreadModels(catalog, flows)
        models.card(
            "$HUB_ENV::thr-1",
            JSONObject()
                .put("id", "thr-1")
                .put("appliedSeq", 10L)
                .put(
                    "engine",
                    JSONObject()
                        .put("runtimeMode", "approval-required")
                        .put("interactionMode", "default")
                        .put("modelSelection", JSONObject().put("instanceId", "codex").put("model", "gpt-5.4")),
                ),
        )
        assertEquals("Supervised", models.current("$HUB_ENV::thr-1").runtimeMode)
    }

    // ---- S1-P0-8: Option IDs/values, Extra High, Persistent, and fastMode preservation ----

    @Test
    fun s1_p0_8_extraHighPersistentAndFastModePreservedAcrossOptionUpdates() {
        assertEquals("xhigh", LiveGoatCoreClientUsageAndCatalog.mapEffortToWire("Extra High"))
        assertEquals("persistent", LiveGoatCoreClientUsageAndCatalog.mapEffortToWire("Persistent"))

        val catalog = LiveGoatCoreClientUsageAndCatalog { 1_000L }
        catalog.handleProvidersFrame(
            HUB_ENV,
            JSONObject().put(
                "providers",
                JSONArray().put(
                    JSONObject()
                        .put("instanceId", "codex")
                        .put("driver", "codex")
                        .put(
                            "probe",
                            JSONObject().put(
                                "models",
                                JSONArray().put(
                                    JSONObject()
                                        .put("slug", "gpt-5.4")
                                        .put("name", "GPT-5.4")
                                        .put(
                                            "capabilities",
                                            JSONObject().put(
                                                "optionDescriptors",
                                                JSONArray()
                                                    .put(
                                                        JSONObject()
                                                            .put("id", "reasoningEffort")
                                                            .put("role", "reasoning")
                                                            .put("type", "select")
                                                            .put(
                                                                "options",
                                                                JSONArray()
                                                                    .put(JSONObject().put("id", "high").put("label", "High"))
                                                                    .put(JSONObject().put("id", "xhigh").put("label", "Extra High")),
                                                            ),
                                                    )
                                                    .put(
                                                        JSONObject()
                                                            .put("id", "fastMode")
                                                            .put("type", "boolean"),
                                                    )
                                                    .put(
                                                        JSONObject()
                                                            .put("id", "persistenceMode")
                                                            .put("type", "boolean"),
                                                    ),
                                            ),
                                        ),
                                ),
                            ),
                        ),
                ),
            ),
        )
        val flows = ConcurrentHashMap<String, MutableStateFlow<ThreadDetailSnapshot?>>()
        val models = LiveThreadModels(catalog, flows)
        models.card(
            "$HUB_ENV::thr-opt",
            JSONObject()
                .put("id", "thr-opt")
                .put("appliedSeq", 5L)
                .put(
                    "engine",
                    JSONObject().put(
                        "modelSelection",
                        JSONObject()
                            .put("instanceId", "codex")
                            .put("model", "gpt-5.4")
                            .put(
                                "options",
                                JSONArray()
                                    .put(JSONObject().put("id", "reasoningEffort").put("value", "high"))
                                    .put(JSONObject().put("id", "fastMode").put("value", true)),
                            ),
                    ),
                ),
        )
        val hydrated = models.current("$HUB_ENV::thr-opt")
        val updatedParams = catalog.buildChangeThreadParams(
            environmentId = HUB_ENV,
            rawThreadId = "thr-opt",
            selection = hydrated.copy(effort = "Extra High"),
            current = hydrated,
        )
        assertNotNull(updatedParams)
        val options = updatedParams!!.getJSONObject("modelSelection").getJSONArray("options")
        val byId = (0 until options.length()).associate { idx ->
            val o = options.getJSONObject(idx)
            o.getString("id") to o.get("value")
        }
        assertEquals("xhigh", byId["reasoningEffort"])
        assertEquals("fastMode must not be wiped when changing reasoning effort", true, byId["fastMode"])
    }

    // ---- S1-P0-9: Server-queued inputs & ThreadCard.startHold (unowned_turn) ----

    @Test
    fun s1_p0_9_serverQueuedInputsAndStartHoldProjectedFromCardAndPage() = runTest(UnconfinedTestDispatcher()) {
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { req ->
            if (req.method == "read_page") {
                true to JSONObject()
                    .put("hasMore", false)
                    .put(
                        "lines",
                        JSONArray().put(
                            JSONObject()
                                .put("seq", 10L)
                                .put("type", "checkpoint")
                                .put(
                                    "card",
                                    JSONObject()
                                        .put("id", "thr-q")
                                        .put("queueRevision", 7L)
                                        .put(
                                            "startHold",
                                            JSONObject()
                                                .put("runId", "run-hold-1")
                                                .put("reason", "unowned_turn")
                                                .put("nativeTurnId", "native-turn-99"),
                                        ),
                                )
                                .put(
                                    "fold",
                                    JSONObject()
                                        .put("queueRevision", 7L)
                                        .put(
                                            "queuedInputs",
                                            JSONArray().put(
                                                JSONObject()
                                                    .put("inputId", "inp-server-1")
                                                    .put("text", "Please run tests next")
                                                    .put("mode", "followup"),
                                            ),
                                        ),
                                ),
                        ),
                    )
                    .toString()
            } else {
                true to "{}"
            }
        }
        val (client, socketId) = attachHubClient(bridge, UnconfinedTestDispatcher(testScheduler))
        val detailFlow = client.observeThread("$HUB_ENV::thr-q")
        bridge.emitInboundFrame(
            HUB_ENV,
            socketId,
            JSONObject()
                .put("type", "card_changed")
                .put(
                    "card",
                    JSONObject()
                        .put("id", "thr-q")
                        .put("title", "Queue Thread")
                        .put("appliedSeq", 10L)
                        .put("queueRevision", 7L)
                        .put(
                            "startHold",
                            JSONObject()
                                .put("runId", "run-hold-1")
                                .put("reason", "unowned_turn")
                                .put("nativeTurnId", "native-turn-99"),
                        ),
                )
                .toString(),
        )
        val snap = detailFlow.value
        assertNotNull(snap)
        val serverQueued = snap!!.outbox.filter { ThreadControlCoordinator.isServerQueuedInputId(it.id) }
        assertEquals(1, serverQueued.size)
        assertEquals("inp-server-1", serverQueued.single().id)
        assertEquals("Please run tests next", serverQueued.single().text)
        assertEquals(
            "native-turn-99",
            ThreadRequestWireParser.extractHeldTurnId(snap.items, scopedThreadId = "$HUB_ENV::thr-q"),
        )
        assertEquals(
            "Unrelated thread must not inherit another thread's startHold",
            null,
            ThreadRequestWireParser.extractHeldTurnId(emptyList(), scopedThreadId = "$HUB_ENV::thr-other"),
        )
        assertEquals(7L, si.goat.mobile.features.threads.ServerQueueAndHoldStore.queueRevisionFor("$HUB_ENV::thr-q"))
        // Live input.changed & input.reordered update server queue immediately.
        bridge.emitInboundFrame(
            HUB_ENV,
            socketId,
            JSONObject()
                .put("type", "thread_event")
                .put("threadId", "thr-q")
                .put(
                    "line",
                    JSONObject()
                        .put("seq", 11L)
                        .put("type", "input.accepted")
                        .put("inputId", "inp-server-2")
                        .put("text", "Second queued message")
                        .put("mode", "followup"),
                )
                .toString(),
        )
        assertEquals(
            listOf("inp-server-1", "inp-server-2"),
            detailFlow.value!!.outbox.filter { ThreadControlCoordinator.isServerQueuedInputId(it.id) }.map { it.id },
        )
        bridge.emitInboundFrame(
            HUB_ENV,
            socketId,
            JSONObject()
                .put("type", "thread_event")
                .put("threadId", "thr-q")
                .put(
                    "line",
                    JSONObject()
                        .put("seq", 12L)
                        .put("type", "input.reordered")
                        .put("queueRevision", 8L)
                        .put("inputIds", JSONArray().put("inp-server-2").put("inp-server-1")),
                )
                .toString(),
        )
        assertEquals(
            listOf("inp-server-2", "inp-server-1"),
            detailFlow.value!!.outbox.filter { ThreadControlCoordinator.isServerQueuedInputId(it.id) }.map { it.id },
        )
        assertEquals(8L, si.goat.mobile.features.threads.ServerQueueAndHoldStore.queueRevisionFor("$HUB_ENV::thr-q"))
    }

    // ---- S1-P0-10 & S1-P1-12: cancel_queued error propagation & errorCode preservation ----

    @Test
    fun s1_p0_10_and_s1_p1_12_cancelQueuedPropagatesHostRejectionAndErrorCode() = runTest(UnconfinedTestDispatcher()) {
        val delegate = FakeNativeClientBridge()
        val errorBridge = object : si.goat.mobile.core.ffi.NativeClientBridge by delegate {
            override fun sendRpcRequest(
                environmentId: String,
                method: String,
                paramsJson: String,
                socketId: String,
                attachmentEpoch: Long,
                clientRequestId: String?,
                timeoutMs: Long?,
                sendViaPen: Boolean,
                nowMs: Long,
            ): si.goat.mobile.core.ffi.NativeRpcOutboundFrame {
                delegate.rpcResponder = if (method == "cancel_queued" || method == "clear_session") null else { _ -> true to "{}" }
                val frame = delegate.sendRpcRequest(environmentId, method, paramsJson, socketId, attachmentEpoch, clientRequestId, timeoutMs, sendViaPen, nowMs)
                if (method == "cancel_queued" || method == "clear_session") {
                    val code = if (method == "cancel_queued") "queue_revision_mismatch" else "invalid_request"
                    val msg = if (method == "cancel_queued") {
                        "Queue changed; refresh and retry."
                    } else {
                        "Resend or drop the unconfirmed message before clearing the session."
                    }
                    delegate.emitChange(
                        NativeClientChange(
                            kind = NativeChangeKind.RPC_RESPONSE_RECEIVED,
                            environmentId = environmentId,
                            requestId = frame.requestId.orEmpty(),
                            method = method,
                            ok = false,
                            errorCodeText = code,
                            errorMessage = msg,
                            revision = 99L,
                        ),
                    )
                }
                return frame
            }
        }
        val (client, socketId) = attachHubClient(delegate, UnconfinedTestDispatcher(testScheduler), clientBridge = errorBridge)
        val cancelResult = client.cancelOutboxItem("$HUB_ENV::thr-1", "inp-server-99")
        assertTrue("cancel_queued rejection must propagate, got $cancelResult", cancelResult is CoreActionResult.Rejected)
        assertEquals("queue_revision_mismatch", (cancelResult as CoreActionResult.Rejected).reason)

        val clearResult = client.clearThreadSession("$HUB_ENV::thr-1")
        assertTrue("clear_session rejection must propagate, got $clearResult", clearResult is CoreActionResult.Rejected)
        assertEquals(
            "errorCode must be preserved on CoreActionResult.Rejected.reason",
            "invalid_request",
            (clearResult as CoreActionResult.Rejected).reason,
        )

        // Cancelling a server-queued input while offline must return Unavailable (never silently Accepted).
        delegate.emitChange(
            NativeClientChange(
                revision = 100L,
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = HUB_ENV,
                socketId = socketId,
                attachmentEpoch = 1L,
                connected = false,
                closeCode = 1006,
            ),
        )
        val offlineCancel = client.cancelOutboxItem("$HUB_ENV::thr-1", "inp-server-99")
        assertTrue("Offline server-queued cancel must return Unavailable, got $offlineCancel", offlineCancel is CoreActionResult.Unavailable)
    }

    // ---- S2-P0-1: Offline attachment messages queue & lazily upload on reconnect ----

    @Test
    fun s2_p0_1_offlineAttachmentMessageQueuesAndUploadsLazilyOnReconnect() = kotlinx.coroutines.runBlocking {
        val bridge = FakeNativeClientBridge()
        var uploadHttpCalls = 0
        var failNextUpload = false
        bridge.rpcResponder = { req ->
            when (req.method) {
                "create_attachment_upload_url" -> if (failNextUpload) {
                    false to JSONObject().put("message", "Upload rejected").toString()
                } else {
                    true to JSONObject().put(
                        "attachmentUpload",
                        JSONObject()
                            .put("attachmentId", "att-srv-1")
                            .put("relativeUrl", "/api/attachments/upload/tok123"),
                    ).toString()
                }
                else -> true to "{}"
            }
        }
        val (client, socketId) = attachHubClient(
            bridge = bridge,
            dispatcher = kotlinx.coroutines.Dispatchers.IO,
            penHttpExecute = { _, _ ->
                uploadHttpCalls += 1
                JSONObject()
                    .put("status", 200)
                    .put(
                        "body",
                        JSONObject()
                            .put("id", "att-srv-1")
                            .put("type", "image")
                            .put("name", "photo.png")
                            .put("mimeType", "image/png")
                            .put("sizeBytes", 4L)
                            .put("blob", JSONObject().put("path", "/tmp/att-srv-1.png").put("sizeBytes", 4L))
                            .toString(),
                    )
            },
            openAttachmentStream = { ByteArrayInputStream(byteArrayOf(1, 2, 3, 4)) },
        )
        try {
        // Wait for startup dialing + initial socket attach to settle on Dispatchers.IO.
        val attachDeadline = System.currentTimeMillis() + 3_000L
        while (System.currentTimeMillis() < attachDeadline && !client.runtime.isConnected(HUB_ENV)) {
            kotlinx.coroutines.delay(15L)
        }
        // Go offline before sending message with attachment.
        bridge.emitChange(
            NativeClientChange(
                revision = 2L,
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = HUB_ENV,
                socketId = socketId,
                attachmentEpoch = 1L,
                connected = false,
                closeCode = 1006,
            ),
        )
        val offlineDeadline = System.currentTimeMillis() + 3_000L
        while (System.currentTimeMillis() < offlineDeadline && client.runtime.isConnected(HUB_ENV)) {
            kotlinx.coroutines.delay(15L)
        }
        val att = ComposerAttachment(
            id = "local-1",
            name = "photo.png",
            kind = AttachmentKind.IMAGE,
            sizeLabel = "4 B",
            mimeType = "image/png",
            sizeBytes = 4L,
            uriString = "file:///tmp/photo.png",
        )
        val queued = client.sendMessageWithOptions("$HUB_ENV::thr-att", "check this", ComposerSelection(), listOf(att))
        assertTrue("Offline message with attachment must queue instead of failing, got $queued", queued is CoreActionResult.QueuedOffline)
        assertEquals(0, uploadHttpCalls)

        // Reconnect via real managed reconnect socket -> lazy upload & send_input!
        client.reconnectNewTaskEnvironment(HUB_ENV)
        val reconnectedSocket = bridge.openedManagedSockets.last { it.first == HUB_ENV }.second.socketId
        bridge.emitChange(
            NativeClientChange(
                revision = 3L,
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = HUB_ENV,
                socketId = reconnectedSocket,
                attachmentEpoch = 2L,
                connected = true,
            ),
        )
        bridge.emitInboundFrame(
            HUB_ENV,
            reconnectedSocket,
            JSONObject().put("type", "phone_hello").put("environmentId", HUB_ENV).toString(),
        )
        val deadline = System.currentTimeMillis() + 3_000L
        while (System.currentTimeMillis() < deadline &&
            (uploadHttpCalls < 1 || bridge.sentRpcs.none { it.method == "send_input" })
        ) {
            kotlinx.coroutines.delay(15L)
        }
        assertEquals(
            "Attachment must be lazily uploaded once host reconnects (rpcs=${bridge.sentRpcs.map { "${it.method}:${it.paramsJson}" }}, sock=$reconnectedSocket, attached=${client.runtime.resolveAttachedSocket(HUB_ENV)?.socketId}, outbox=${bridge.listOutboxEntries(HUB_ENV)})",
            1,
            uploadHttpCalls,
        )
        val sendRpc = bridge.sentRpcs.lastOrNull { it.method == "send_input" }
        assertNotNull("send_input must dispatch after lazy attachment upload", sendRpc)
        val sentAttachments = JSONObject(sendRpc!!.paramsJson).optJSONArray("attachments")
        assertNotNull(sentAttachments)
        assertEquals("att-srv-1", sentAttachments!!.getJSONObject(0).getString("id"))

        // Permanent upload failure marks outbox entry FAILED (never spins forever).
        bridge.emitChange(
            NativeClientChange(
                revision = 4L,
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = HUB_ENV,
                socketId = reconnectedSocket,
                attachmentEpoch = 2L,
                connected = false,
                closeCode = 1006,
            ),
        )
        val offline2Deadline = System.currentTimeMillis() + 3_000L
        while (System.currentTimeMillis() < offline2Deadline && client.runtime.isConnected(HUB_ENV)) {
            kotlinx.coroutines.delay(15L)
        }
        failNextUpload = true
        val queuedFail = client.sendMessageWithOptions("$HUB_ENV::thr-att", "fail upload", ComposerSelection(), listOf(att))
        assertTrue(queuedFail is CoreActionResult.QueuedOffline)
        client.reconnectNewTaskEnvironment(HUB_ENV)
        val reconnectedSocket2 = bridge.openedManagedSockets.last { it.first == HUB_ENV }.second.socketId
        bridge.emitChange(
            NativeClientChange(
                revision = 5L,
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = HUB_ENV,
                socketId = reconnectedSocket2,
                attachmentEpoch = 3L,
                connected = true,
            ),
        )
        val failDeadline = System.currentTimeMillis() + 3_000L
        while (System.currentTimeMillis() < failDeadline &&
            bridge.listOutboxEntries(HUB_ENV).none { it.status == si.goat.mobile.features.threads.OutboxStatus.FAILED }
        ) {
            kotlinx.coroutines.delay(15L)
        }
        assertTrue(
            "Permanent attachment upload failure must mark outbox entry FAILED",
            bridge.listOutboxEntries(HUB_ENV).any { it.status == si.goat.mobile.features.threads.OutboxStatus.FAILED },
        )

        // Verify file URI rebasing when app-private directory moves across launches.
        val tempDir = java.io.File.createTempFile("goat-rebase-dir", "").apply { delete(); mkdirs() }
        try {
            val movedFile = java.io.File(tempDir, "moved-pic.png").apply { writeBytes(byteArrayOf(7, 8, 9)) }
            val rebased = si.goat.mobile.core.rpc.OutboxAttachmentUploadHelper.rebaseFileUriIfMoved(
                uriString = "file:///old/container/moved-pic.png",
                currentAppDirs = listOf(tempDir),
            )
            assertEquals(Uri.fromFile(movedFile).toString(), rebased)
        } finally {
            tempDir.deleteRecursively()
        }
        } finally {
            client.runtime.scope.coroutineContext[kotlinx.coroutines.Job]?.cancel()
        }
    }

    // ---- S1-P1-11: persistenceMode reads live thread model & preserves non-reasoning options ----

    @Test
    fun s1_p1_11_persistenceModeReadsHydratedSelectionAndPreservesDescriptorOptions() = runTest(UnconfinedTestDispatcher()) {
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { true to "{}" }
        val (client, socketId) = attachHubClient(bridge, UnconfinedTestDispatcher(testScheduler))
        bridge.emitInboundFrame(
            HUB_ENV,
            socketId,
            JSONObject().put(
                "type",
                "providers",
            ).put(
                "providers",
                JSONArray().put(
                    JSONObject()
                        .put("instanceId", "antigravity")
                        .put("driver", "antigravity")
                        .put(
                            "probe",
                            JSONObject().put(
                                "models",
                                JSONArray().put(
                                    JSONObject()
                                        .put("slug", "gemini-4")
                                        .put("name", "Gemini 4")
                                        .put(
                                            "capabilities",
                                            JSONObject().put(
                                                "optionDescriptors",
                                                JSONArray()
                                                    .put(
                                                        JSONObject()
                                                            .put("id", "thought_level")
                                                            .put("role", "reasoning")
                                                            .put("type", "select")
                                                            .put("options", JSONArray().put(JSONObject().put("id", "xhigh").put("label", "Extra High"))),
                                                    )
                                                    .put(JSONObject().put("id", "fastMode").put("type", "boolean"))
                                                    .put(JSONObject().put("id", "persistenceMode").put("type", "boolean")),
                                            ),
                                        ),
                                ),
                            ),
                        ),
                ),
            ).toString(),
        )
        bridge.emitInboundFrame(
            HUB_ENV,
            socketId,
            JSONObject()
                .put("type", "card_changed")
                .put(
                    "card",
                    JSONObject()
                        .put("id", "thr-pers")
                        .put("appliedSeq", 3L)
                        .put(
                            "engine",
                            JSONObject().put(
                                "modelSelection",
                                JSONObject()
                                    .put("instanceId", "antigravity")
                                    .put("model", "gemini-4")
                                    .put(
                                        "options",
                                        JSONArray()
                                            .put(JSONObject().put("id", "thought_level").put("value", "xhigh"))
                                            .put(JSONObject().put("id", "fastMode").put("value", true))
                                            .put(JSONObject().put("id", "persistenceMode").put("value", true)),
                                    ),
                            ),
                        ),
                )
                .toString(),
        )
        val initial = client.getThreadPersistenceState("$HUB_ENV::thr-pers")
        assertTrue(initial is si.goat.mobile.features.devtools.CoreValueResult.Success)
        assertTrue(
            "getThreadPersistenceState must read hydrated persistenceMode from LiveThreadModels",
            (initial as si.goat.mobile.features.devtools.CoreValueResult.Success).value.enabled,
        )

        val setRes = client.setThreadPersistenceEnabled("$HUB_ENV::thr-pers", false)
        assertTrue(setRes is si.goat.mobile.features.devtools.CoreValueResult.Success)
        val changeRpc = bridge.sentRpcs.last { it.method == "change_thread" }
        val opts = JSONObject(changeRpc.paramsJson).getJSONObject("modelSelection").getJSONArray("options")
        val map = (0 until opts.length()).associate { i -> opts.getJSONObject(i).getString("id") to opts.getJSONObject(i).get("value") }
        assertEquals("thought_level must be used instead of hardcoded reasoningEffort", "xhigh", map["thought_level"])
        assertEquals("fastMode must be preserved when toggling persistenceMode", true, map["fastMode"])
        assertEquals(false, map["persistenceMode"])
    }

    // ---- S1-P1-13: sendChatApproval / stopStalledWork / waitOnStalledWork use fleet relay ----

    @Test
    fun s1_p1_13_chatApprovalAndStalledWorkRouteThroughFleetRelay() = runTest(UnconfinedTestDispatcher()) {
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { true to "{}" }
        val (client, socketId) = attachHubClient(bridge, UnconfinedTestDispatcher(testScheduler))
        // Announce a remote peer card relayed through HUB_ENV.
        bridge.emitInboundFrame(
            HUB_ENV,
            socketId,
            JSONObject()
                .put("type", "card_changed")
                .put(
                    "card",
                    JSONObject()
                        .put("id", "thr-remote-1")
                        .put("title", "Remote Worker")
                        .put("machine", JSONObject().put("nodeId", "peer-linux").put("name", "Linux Box")),
                )
                .toString(),
        )
        // Rust R-19A CLIENT_FRAME_LOCAL_ONLY: send_chat_approval, work_stall_stop, and
        // work_stall_wait fail closed on relayed remote peers and succeed on a direct local host
        // without a `machine` field (`crates/goat2-contracts`).
        val remoteApprovalRes = client.sendChatApproval(
            threadId = "peer-linux::thr-remote-1",
            text = "yes",
            binding = ChatApprovalBinding(
                requestId = "req-1",
                approvalContentHash = "hash-1",
                cardRevision = 2L,
                expiresAtMs = 9_999_999L,
            ),
        )
        val remoteStopRes = client.stopStalledWork("peer-linux::thr-remote-1", "run-1", "2026-12-22T00:00:00Z")
        val remoteWaitRes = client.waitOnStalledWork("peer-linux::thr-remote-1", "run-1", "2026-12-22T00:00:00Z")
        assertTrue(remoteApprovalRes is CoreActionResult.Unavailable)
        assertTrue(remoteStopRes is CoreActionResult.Unavailable)
        assertTrue(remoteWaitRes is CoreActionResult.Unavailable)

        val localApprovalRes = client.sendChatApproval(
            threadId = "$HUB_ENV::thr-local-1",
            text = "yes",
            binding = ChatApprovalBinding(
                requestId = "req-2",
                approvalContentHash = "hash-2",
                cardRevision = 2L,
                expiresAtMs = 9_999_999L,
            ),
        )
        val localStopRes = client.stopStalledWork("$HUB_ENV::thr-local-1", "run-2", "2026-12-22T00:00:00Z")
        val localWaitRes = client.waitOnStalledWork("$HUB_ENV::thr-local-1", "run-2", "2026-12-22T00:00:00Z")
        assertEquals(CoreActionResult.Accepted, localApprovalRes)
        assertEquals(CoreActionResult.Accepted, localStopRes)
        assertEquals(CoreActionResult.Accepted, localWaitRes)
        for (method in listOf("send_chat_approval", "work_stall_stop", "work_stall_wait")) {
            val rpc = bridge.sentRpcs.lastOrNull { it.method == method }
            assertNotNull("Expected $method RPC dispatched on direct local host", rpc)
            val params = JSONObject(rpc!!.paramsJson)
            assertEquals("thr-local-1", params.getString("threadId"))
            assertFalse(
                "$method is CLIENT_FRAME_LOCAL_ONLY in Rust R-19A and must omit machine",
                params.has("machine"),
            )
        }
    }

    // ---- S2-P1-14: Composer KO localization ----

    @Test
    fun s2_p1_14_composerCopyLocalizesInKorean() {
        Locale.setDefault(Locale.KOREAN)
        val readyPlaceholder = composerPlaceholderText(ThreadUiState(hasSnapshot = true))
        val offlinePlaceholder = composerPlaceholderText(ThreadUiState(hasSnapshot = false))
        val declinePlaceholder = composerPlaceholderText(ThreadUiState(hasSnapshot = true), hasPendingApproval = true)
        assertFalse("Ready placeholder must localize in KO, got '$readyPlaceholder'", readyPlaceholder == "Ask anything")
        assertFalse("Offline placeholder must localize in KO, got '$offlinePlaceholder'", offlinePlaceholder == "Connect a host to message")
        assertFalse("Pending-approval placeholder must localize in KO, got '$declinePlaceholder'", declinePlaceholder == "Decline with feedback")

        val sel = ComposerSelection(modelId = "gpt-5.4", modelLabel = "GPT-5.4", effort = "High", mode = "Fast")
        val model = ComposerModelOption("gpt-5.4", "GPT-5.4", "Codex", efforts = listOf("High"), modes = listOf("Standard", "Fast"))
        val a11y = composerChipAccessibilityLabel(sel, composerChipIndicators(sel, model))
        assertFalse("Chip accessibility label must localize in KO, got '$a11y'", a11y.contains("Change model and effort"))
        assertTrue(a11y.contains("모델 GPT-5.4"))
        assertTrue(a11y.contains("빠름"))
    }

    // ---- S1-P1-12: ThreadWorkspaceStrategy.ExistingWorktree closed-schema codec ----

    @Test
    fun s1_p1_12_existingWorktreeWireCodecValidatesAbsolutePath() {
        val valid = si.goat.mobile.features.threads.ThreadControlWireCodec.changeThreadWorkspaceParams(
            rawThreadId = "thr-1",
            workspaceStrategy = si.goat.mobile.features.threads.ThreadWorkspaceStrategy.ExistingWorktree(
                worktreePath = "/Users/dev/wt-feature",
                branch = "feat/demo",
            ),
        )
        assertNotNull(valid)
        val ws = valid!!.getJSONObject("workspaceStrategy")
        assertEquals("existing_worktree", ws.getString("type"))
        assertEquals("/Users/dev/wt-feature", ws.getString("worktreePath"))
        assertEquals("feat/demo", ws.getString("branch"))

        // Relative path or control chars must be rejected fail-closed.
        assertEquals(
            null,
            si.goat.mobile.features.threads.ThreadControlWireCodec.changeThreadWorkspaceParams(
                rawThreadId = "thr-1",
                workspaceStrategy = si.goat.mobile.features.threads.ThreadWorkspaceStrategy.ExistingWorktree(
                    worktreePath = "relative/wt",
                ),
            ),
        )
    }

    // ---- S1-P0-10: Sheet pop guard & EN/KO reset_preflight_blocker UX ----

    @Test
    fun s1_p0_10_sheetPopGuardKeepsSheetOpenAndFormatsBlockerEnKo() = runTest(UnconfinedTestDispatcher()) {
        var popped = false
        var shownError: String? = null
        val guard = si.goat.mobile.features.threads.detail.ThreadModelPickerPopGuard(
            scope = this,
            onPop = { popped = true },
            onError = { shownError = it },
        )
        guard.onSelectAction {
            CoreActionResult.Rejected(
                message = "Resend or drop the unconfirmed message before clearing the session.",
                reason = "invalid_request",
            )
        }
        assertFalse("Sheet must stay open when commit is rejected", popped)
        assertNotNull(shownError)
        assertTrue(shownError!!.contains("unconfirmed message"))

        val koBlocker = si.goat.mobile.features.threads.detail.ComposerCopy.formatBlockerError(
            message = "Resend or drop the unconfirmed message before clearing the session.",
            reason = "invalid_request",
            ko = true,
        )
        assertTrue("KO blocker copy must localize cleanly, got '$koBlocker'", koBlocker.contains("확인되지 않은 메시지"))
    }

    // ---- S2-P1-6: 48dp jump-to-bottom, ComposerConnectionNotice, and hardware Enter ----

    @Test
    fun s2_p1_6_jumpThresholdConnectionNoticeAndHardwareEnterBehavior() {
        // 1. 48dp jump-to-bottom threshold (never triggers on 1px jitter).
        assertFalse(si.goat.mobile.features.threads.detail.ThreadFeedEndFollow.shouldShowJumpToBottom(0, 1, 144))
        assertFalse(si.goat.mobile.features.threads.detail.ThreadFeedEndFollow.shouldShowJumpToBottom(0, 144, 144))
        assertTrue(si.goat.mobile.features.threads.detail.ThreadFeedEndFollow.shouldShowJumpToBottom(0, 145, 144))
        assertTrue(si.goat.mobile.features.threads.detail.ThreadFeedEndFollow.shouldShowJumpToBottom(1, 0, 144))

        // 2. ComposerConnectionNotice with 5s reconnect grace + EN/KO formatting.
        assertEquals(
            null,
            si.goat.mobile.features.threads.detail.ComposerConnectionNotice.resolve(
                phase = si.goat.mobile.features.threads.detail.ComposerConnectionPhase.CONNECTED,
                machineLabel = "Mac Studio",
                snapshotCapturedAtMs = 10_000L,
                nowMs = 70_000L,
            ),
        )
        assertEquals(
            null,
            si.goat.mobile.features.threads.detail.ComposerConnectionNotice.resolve(
                phase = si.goat.mobile.features.threads.detail.ComposerConnectionPhase.RECONNECTING,
                machineLabel = "Mac Studio",
                snapshotCapturedAtMs = 10_000L,
                nowMs = 14_000L,
                liveReconnectStartedAtMs = 10_000L,
            ),
        )
        val afterGrace = si.goat.mobile.features.threads.detail.ComposerConnectionNotice.resolve(
            phase = si.goat.mobile.features.threads.detail.ComposerConnectionPhase.RECONNECTING,
            machineLabel = "Mac Studio",
            snapshotCapturedAtMs = 10_000L,
            nowMs = 75_000L,
            liveReconnectStartedAtMs = 10_000L,
            isKorean = false,
        )
        assertNotNull(afterGrace)
        assertTrue(afterGrace!!.showsSpinner)
        assertTrue(afterGrace.rowText.contains("Reconnecting to Mac Studio"))

        val offlineKo = si.goat.mobile.features.threads.detail.ComposerConnectionNotice.resolve(
            phase = si.goat.mobile.features.threads.detail.ComposerConnectionPhase.OFFLINE,
            machineLabel = "Mac Studio",
            snapshotCapturedAtMs = 10_000L,
            nowMs = 190_000L,
            isKorean = true,
        )
        assertNotNull(offlineKo)
        assertTrue(offlineKo!!.isOffline)
        assertTrue(offlineKo.rowText.contains("Mac Studio 오프라인"))
        assertTrue(offlineKo.rowText.contains("3분 전"))

        // 3. Hardware Enter behavior matching SettingsReturnKeyBehavior.
        assertEquals(
            si.goat.mobile.features.threads.detail.ComposerReturnKeyDecision.Send(alternate = false),
            si.goat.mobile.features.threads.detail.ComposerReturnKeyDecision.decide(
                si.goat.mobile.features.settings.notifications.SettingsReturnKeyBehavior.SEND_MESSAGE,
                si.goat.mobile.features.threads.detail.ComposerReturnKeyModifiers(),
            ),
        )
        assertEquals(
            si.goat.mobile.features.threads.detail.ComposerReturnKeyDecision.Newline,
            si.goat.mobile.features.threads.detail.ComposerReturnKeyDecision.decide(
                si.goat.mobile.features.settings.notifications.SettingsReturnKeyBehavior.SEND_MESSAGE,
                si.goat.mobile.features.threads.detail.ComposerReturnKeyModifiers(shift = true),
            ),
        )
        assertEquals(
            si.goat.mobile.features.threads.detail.ComposerReturnKeyDecision.Send(alternate = true),
            si.goat.mobile.features.threads.detail.ComposerReturnKeyDecision.decide(
                si.goat.mobile.features.settings.notifications.SettingsReturnKeyBehavior.SEND_MESSAGE,
                si.goat.mobile.features.threads.detail.ComposerReturnKeyModifiers(commandOrCtrl = true),
            ),
        )
        assertEquals(
            si.goat.mobile.features.threads.detail.ComposerReturnKeyDecision.Newline,
            si.goat.mobile.features.threads.detail.ComposerReturnKeyDecision.decide(
                si.goat.mobile.features.settings.notifications.SettingsReturnKeyBehavior.INSERT_NEW_LINE,
                si.goat.mobile.features.threads.detail.ComposerReturnKeyModifiers(),
            ),
        )
        assertEquals(
            si.goat.mobile.features.threads.detail.ComposerReturnKeyDecision.Send(alternate = false),
            si.goat.mobile.features.threads.detail.ComposerReturnKeyDecision.decide(
                si.goat.mobile.features.settings.notifications.SettingsReturnKeyBehavior.INSERT_NEW_LINE,
                si.goat.mobile.features.threads.detail.ComposerReturnKeyModifiers(commandOrCtrl = true),
            ),
        )
    }

    // ---- Urgent Build 19 Soak QA P0 (Board seq 920): Offline/uncached Working & Settled threads ----

    @Test
    fun seq920_p0_offlineUncachedWorkingThreadNeverRendersBlankAndAutoReloadsOnReconnect() = runTest(UnconfinedTestDispatcher()) {
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { req ->
            if (req.method == "read_page") {
                true to JSONObject()
                    .put("hasMore", false)
                    .put(
                        "lines",
                        JSONArray().put(
                            JSONObject()
                                .put("seq", 2L)
                                .put("type", "item.completed")
                                .put(
                                    "item",
                                    JSONObject()
                                        .put("id", "msg-working-1")
                                        .put("type", "user_message")
                                        .put("text", "Run the soak test"),
                                ),
                        ),
                    )
                    .toString()
            } else {
                true to "{}"
            }
        }
        val (client, socketId) = attachHubClient(bridge, UnconfinedTestDispatcher(testScheduler))
        // Host reports a Working thread card, then disconnects before thread detail is ever cached.
        bridge.emitInboundFrame(
            HUB_ENV,
            socketId,
            JSONObject()
                .put("type", "card_changed")
                .put(
                    "card",
                    JSONObject()
                        .put("id", "thr-working-uncached")
                        .put("title", "Working Soak Thread")
                        .put("status", "working")
                        .put("runState", "running")
                        .put("appliedSeq", 5L),
                )
                .toString(),
        )
        bridge.emitChange(
            NativeClientChange(
                revision = 2L,
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = HUB_ENV,
                socketId = socketId,
                attachmentEpoch = 1L,
                connected = false,
                closeCode = 1006,
            ),
        )
        val scopedId = "$HUB_ENV::thr-working-uncached"
        val controller = si.goat.mobile.features.threads.detail.ThreadFeedController(
            threadId = scopedId,
            coreClient = client,
            scope = backgroundScope,
        )
        advanceTimeBy(5_100) // A drop of a moment says nothing.
        val offlineState = controller.uiState.value
        assertTrue(
            "Offline uncached Working thread must project Unavailable (never Ready/blank white screen), got ${offlineState.presentation}",
            offlineState.presentation is si.goat.mobile.features.threads.detail.ThreadContentPresentation.Unavailable,
        )
        assertTrue(
            "Offline uncached Working thread must offer Retry",
            si.goat.mobile.features.threads.detail.canRetryThreadContentPresentation(offlineState.presentation),
        )

        // Retry triggers reconnect attempt for the thread's environment.
        val openedBeforeRetry = bridge.openedManagedSockets.size
        val vm = si.goat.mobile.features.threads.detail.ThreadViewModel(
            threadId = scopedId,
            coreClient = client,
            scope = backgroundScope,
        )
        vm.retryLoad()
        assertTrue(
            "Retry button on offline uncached thread must trigger host reconnect dial",
            bridge.openedManagedSockets.size > openedBeforeRetry,
        )

        // Once the socket reconnects, the thread auto-reloads via read_page and transitions to Ready.
        val reconnectedSocket = bridge.openedManagedSockets.last { it.first == HUB_ENV }.second.socketId
        bridge.emitChange(
            NativeClientChange(
                revision = 3L,
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = HUB_ENV,
                socketId = reconnectedSocket,
                attachmentEpoch = 2L,
                connected = true,
            ),
        )
        val recoveredState = controller.uiState.value
        assertEquals(
            true,
            recoveredState.presentation is si.goat.mobile.features.threads.detail.ThreadContentPresentation.Ready,
        )
        assertTrue(
            "Recovered Working thread must display loaded messages after reconnect",
            bridge.sentRpcs.any { it.method == "read_page" && it.paramsJson.contains("thr-working-uncached") },
        )
        assertTrue(recoveredState.rows.isNotEmpty())
    }

    @Test
    fun seq920_p0_offlineUncachedSettledThreadNeverRendersFalseEmptyAndDistinguishesLoadedEmpty() = runTest(UnconfinedTestDispatcher()) {
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { req ->
            if (req.method == "read_page") {
                true to JSONObject().put("hasMore", false).put("lines", JSONArray()).toString()
            } else {
                true to "{}"
            }
        }
        val (client, socketId) = attachHubClient(bridge, UnconfinedTestDispatcher(testScheduler))
        bridge.emitInboundFrame(
            HUB_ENV,
            socketId,
            JSONObject()
                .put("type", "card_changed")
                .put(
                    "card",
                    JSONObject()
                        .put("id", "thr-settled-uncached")
                        .put("title", "Settled Uncached Thread")
                        .put("status", "idle")
                        .put("appliedSeq", 3L),
                )
                .toString(),
        )
        bridge.emitChange(
            NativeClientChange(
                revision = 2L,
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = HUB_ENV,
                socketId = socketId,
                attachmentEpoch = 1L,
                connected = false,
                closeCode = 1006,
            ),
        )
        Locale.setDefault(Locale.KOREA)
        val scopedId = "$HUB_ENV::thr-settled-uncached"
        val controller = si.goat.mobile.features.threads.detail.ThreadFeedController(
            threadId = scopedId,
            coreClient = client,
            scope = backgroundScope,
        )
        advanceTimeBy(5_100) // A drop of a moment says nothing.
        val offlineState = controller.uiState.value
        assertTrue(
            "Offline uncached settled thread must project Unavailable (never Ready/false 'No conversation yet'), got ${offlineState.presentation}",
            offlineState.presentation is si.goat.mobile.features.threads.detail.ThreadContentPresentation.Unavailable,
        )
        val koUnavailable = offlineState.presentation as si.goat.mobile.features.threads.detail.ThreadContentPresentation.Unavailable
        assertEquals(si.goat.mobile.features.threads.detail.ThreadLoadProblem.NOTHING_SAVED, koUnavailable.problem)
        assertTrue(si.goat.mobile.features.threads.detail.canRetryThreadContentPresentation(koUnavailable))

        // Reconnect with genuinely empty read_page -> transitions honestly to Ready (loaded & truly empty).
        client.reconnectNewTaskEnvironment(HUB_ENV)
        val reconnectedSocket = bridge.openedManagedSockets.last { it.first == HUB_ENV }.second.socketId
        bridge.emitChange(
            NativeClientChange(
                revision = 3L,
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = HUB_ENV,
                socketId = reconnectedSocket,
                attachmentEpoch = 2L,
                connected = true,
            ),
        )
        assertEquals(
            "Loaded & truly empty thread must transition to Ready",
            true,
            controller.uiState.value.presentation is si.goat.mobile.features.threads.detail.ThreadContentPresentation.Ready,
        )
    }

    // ---- C-Gate R1 regressions: Rust input.changed{position}/startsRun/seq-race, /clear draft, bg+remote seq-920, persistence chip ----

    @Test
    fun cgate_r1_rustInputChangedPositionStartsRunSeqRaceAndCaughtUpFold() = runTest(UnconfinedTestDispatcher()) {
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { true to "{}" }
        val (client, socketId) = attachHubClient(bridge, UnconfinedTestDispatcher(testScheduler))
        val scopedId = "$HUB_ENV::thr-cg-q"
        val detailFlow = client.observeThread(scopedId)

        // 1. thread_caught_up fold hydrates queuedInputs while excluding startingInputIds.
        bridge.emitInboundFrame(
            HUB_ENV,
            socketId,
            JSONObject()
                .put("type", "thread_caught_up")
                .put("threadId", "thr-cg-q")
                .put(
                    "fold",
                    JSONObject()
                        .put("activeRunId", "run-1")
                        .put("startingInputIds", JSONArray().put("inp-starting"))
                        .put(
                            "queuedInputs",
                            JSONArray()
                                .put(JSONObject().put("inputId", "inp-starting").put("text", "Run start").put("mode", "followup"))
                                .put(JSONObject().put("inputId", "inp-a").put("text", "First").put("mode", "followup"))
                                .put(JSONObject().put("inputId", "inp-b").put("text", "Second").put("mode", "followup")),
                        ),
                )
                .toString(),
        )
        assertEquals(
            listOf("inp-a", "inp-b"),
            detailFlow.value!!.outbox.filter { ThreadControlCoordinator.isServerQueuedInputId(it.id) }.map { it.id },
        )

        // 2. card_changed(appliedSeq=20) arrives BEFORE thread_event(seq=20) input.changed { position: 0 } -> must STILL reorder!
        bridge.emitInboundFrame(
            HUB_ENV,
            socketId,
            JSONObject()
                .put("type", "card_changed")
                .put("card", JSONObject().put("id", "thr-cg-q").put("title", "Q").put("appliedSeq", 20L))
                .toString(),
        )
        bridge.emitInboundFrame(
            HUB_ENV,
            socketId,
            JSONObject()
                .put("type", "thread_event")
                .put("threadId", "thr-cg-q")
                .put(
                    "line",
                    JSONObject()
                        .put("seq", 20L)
                        .put("type", "input.changed")
                        .put("inputId", "inp-b")
                        .put("position", 0),
                )
                .toString(),
        )
        assertEquals(
            listOf("inp-b", "inp-a"),
            detailFlow.value!!.outbox.filter { ThreadControlCoordinator.isServerQueuedInputId(it.id) }.map { it.id },
        )

        // 3. input.accepted { startsRun: true } stays out of queue until input.changed { startsRun: false } withdraws admission.
        bridge.emitInboundFrame(
            HUB_ENV,
            socketId,
            JSONObject()
                .put("type", "thread_event")
                .put("threadId", "thr-cg-q")
                .put(
                    "line",
                    JSONObject()
                        .put("seq", 21L)
                        .put("type", "input.accepted")
                        .put("inputId", "inp-c")
                        .put("text", "Starting turn")
                        .put("startsRun", true),
                )
                .toString(),
        )
        assertEquals(
            listOf("inp-b", "inp-a"),
            detailFlow.value!!.outbox.filter { ThreadControlCoordinator.isServerQueuedInputId(it.id) }.map { it.id },
        )
        bridge.emitInboundFrame(
            HUB_ENV,
            socketId,
            JSONObject()
                .put("type", "thread_event")
                .put("threadId", "thr-cg-q")
                .put(
                    "line",
                    JSONObject()
                        .put("seq", 22L)
                        .put("type", "input.changed")
                        .put("inputId", "inp-c")
                        .put("startsRun", false),
                )
                .toString(),
        )
        assertEquals(
            listOf("inp-b", "inp-a", "inp-c"),
            detailFlow.value!!.outbox.filter { ThreadControlCoordinator.isServerQueuedInputId(it.id) }.map { it.id },
        )

        // 4. input.steering removes from queue; declined steer puts it back at FRONT of queue.
        bridge.emitInboundFrame(
            HUB_ENV,
            socketId,
            JSONObject()
                .put("type", "thread_event")
                .put("threadId", "thr-cg-q")
                .put("line", JSONObject().put("seq", 23L).put("type", "input.steering").put("inputId", "inp-c").put("runId", "run-1"))
                .toString(),
        )
        assertEquals(
            listOf("inp-b", "inp-a"),
            detailFlow.value!!.outbox.filter { ThreadControlCoordinator.isServerQueuedInputId(it.id) }.map { it.id },
        )
        bridge.emitInboundFrame(
            HUB_ENV,
            socketId,
            JSONObject()
                .put("type", "thread_event")
                .put("threadId", "thr-cg-q")
                .put(
                    "line",
                    JSONObject()
                        .put("seq", 24L)
                        .put("type", "input.delivered")
                        .put("inputId", "inp-c")
                        .put("as", "steer")
                        .put("outcome", "declined"),
                )
                .toString(),
        )
        assertEquals(
            listOf("inp-c", "inp-b", "inp-a"),
            detailFlow.value!!.outbox.filter { ThreadControlCoordinator.isServerQueuedInputId(it.id) }.map { it.id },
        )
    }

    @Test
    fun cgate_r1_clearSendPreservesDraftOnRejectionAndPersistenceChipAndFastModeReset() = runTest(UnconfinedTestDispatcher()) {
        val delegate = FakeNativeClientBridge()
        val bridge = object : si.goat.mobile.core.ffi.NativeClientBridge by delegate {
            override fun sendRpcRequest(
                environmentId: String,
                method: String,
                paramsJson: String,
                socketId: String,
                attachmentEpoch: Long,
                clientRequestId: String?,
                timeoutMs: Long?,
                sendViaPen: Boolean,
                nowMs: Long,
            ): si.goat.mobile.core.ffi.NativeRpcOutboundFrame {
                val frame = delegate.sendRpcRequest(environmentId, method, paramsJson, socketId, attachmentEpoch, clientRequestId, timeoutMs, sendViaPen, nowMs)
                if (method == "clear_session") {
                    delegate.emitChange(
                        NativeClientChange(
                            kind = NativeChangeKind.RPC_RESPONSE_RECEIVED,
                            environmentId = environmentId,
                            requestId = frame.requestId.orEmpty(),
                            method = method,
                            ok = false,
                            errorCodeText = "reset_preflight_blocker",
                            errorMessage = "Resolve pending requests before clearing.",
                            revision = 88L,
                        ),
                    )
                }
                return frame
            }
        }
        val (client, _) = attachHubClient(delegate, UnconfinedTestDispatcher(testScheduler), clientBridge = bridge)
        val vm = si.goat.mobile.features.threads.detail.ThreadViewModel(
            threadId = "$HUB_ENV::thr-clear",
            coreClient = client,
            scope = backgroundScope,
        )
        vm.updateDraftText("/clear")
        vm.sendMessage()
        assertEquals("Typing /clear + Send must preserve draftText when clear_session is rejected", "/clear", vm.uiState.value.draftText)
        assertNotNull(vm.uiState.value.feedbackMessage)

        // S1-P0-8 / S1-P1-11: composerChipIndicators reflects optionSelections["persistenceMode"] and chooseMode exits Persistent.
        val persistentByOpt = ComposerSelection(
            modelId = "gemini-4",
            modelLabel = "Gemini 4",
            effort = "High",
            mode = "Standard",
            optionSelections = mapOf("persistenceMode" to si.goat.mobile.features.threads.ComposerOptionValue.Flag(true)),
        )
        assertTrue(composerChipIndicators(persistentByOpt, null).persistent)
        val exited = si.goat.mobile.features.threads.detail.ModelPickerState.open(persistentByOpt).chooseMode("Code")
        assertFalse(si.goat.mobile.features.threads.detail.ModelPickerState.isPersistent(exited.draft))

        // S1-P0-8: LiveThreadModels resets mode from "Fast" to "Standard" when fastMode turns false without interactionMode.
        val catalog = LiveGoatCoreClientUsageAndCatalog { 0L }
        val flows = ConcurrentHashMap<String, MutableStateFlow<ThreadDetailSnapshot?>>()
        val models = LiveThreadModels(catalog, flows)
        models.card(
            "$HUB_ENV::thr-fast",
            JSONObject()
                .put("id", "thr-fast")
                .put("appliedSeq", 1L)
                .put(
                    "engine",
                    JSONObject().put(
                        "modelSelection",
                        JSONObject()
                            .put("instanceId", "codex")
                            .put("model", "gpt-5.4")
                            .put("options", JSONArray().put(JSONObject().put("id", "fastMode").put("value", true))),
                    ),
                ),
        )
        assertEquals("Fast", models.current("$HUB_ENV::thr-fast").mode)
        models.card(
            "$HUB_ENV::thr-fast",
            JSONObject()
                .put("id", "thr-fast")
                .put("appliedSeq", 2L)
                .put(
                    "engine",
                    JSONObject().put(
                        "modelSelection",
                        JSONObject()
                            .put("instanceId", "codex")
                            .put("model", "gpt-5.4")
                            .put("options", JSONArray().put(JSONObject().put("id", "fastMode").put("value", false))),
                    ),
                ),
        )
        assertEquals("Standard", models.current("$HUB_ENV::thr-fast").mode)
    }

    @Test
    fun cgate_r1_backgroundedOfflineThreadAndOfflineRemotePeerAutoReloadOnRecovery() = runTest(UnconfinedTestDispatcher()) {
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { req ->
            if (req.method == "read_page") {
                true to JSONObject()
                    .put("hasMore", false)
                    .put(
                        "lines",
                        JSONArray().put(
                            JSONObject()
                                .put("seq", 4L)
                                .put("type", "item.completed")
                                .put("item", JSONObject().put("id", "msg-bg-1").put("type", "user_message").put("text", "Recovered after bg")),
                        ),
                    )
                    .toString()
            } else {
                true to "{}"
            }
        }
        val (client, socketId) = attachHubClient(bridge, UnconfinedTestDispatcher(testScheduler))
        // 1. Offline remote peer while hub is ONLINE -> isConnected(peer) MUST be false and project Unavailable.
        val peerNode = "peer-mac-mini"
        bridge.emitInboundFrame(
            HUB_ENV,
            socketId,
            JSONObject()
                .put("type", "cards_changed")
                .put(
                    "cards",
                    JSONArray().put(
                        JSONObject()
                            .put("id", "thr-remote-off")
                            .put("title", "Remote Peer Thread")
                            .put("status", "working")
                            .put("machine", JSONObject().put("nodeId", peerNode).put("name", "Mac Mini")),
                    ),
                )
                .toString(),
        )
        bridge.emitInboundFrame(
            HUB_ENV,
            socketId,
            JSONObject()
                .put("type", "fleet_summary")
                .put(
                    "machines",
                    JSONArray().put(
                        JSONObject()
                            .put("nodeId", peerNode)
                            .put("name", "Mac Mini")
                            .put("state", "offline")
                            .put("path", "relay"),
                    ),
                )
                .toString(),
        )
        assertFalse("Offline remote fleet peer must report isConnected == false even when hub is online", client.runtime.isConnected(peerNode))
        val remoteController = si.goat.mobile.features.threads.detail.ThreadFeedController(
            threadId = "$peerNode::thr-remote-off",
            coreClient = client,
            scope = backgroundScope,
        )
        advanceTimeBy(5_100) // A drop of a moment says nothing.
        assertTrue(
            "Offline remote peer uncached Working thread must project Unavailable, got ${remoteController.uiState.value.presentation}",
            remoteController.uiState.value.presentation is si.goat.mobile.features.threads.detail.ThreadContentPresentation.Unavailable,
        )
        // Peer comes online via fleet_summary update -> auto-reloads observed uncached thread!
        bridge.emitInboundFrame(
            HUB_ENV,
            socketId,
            JSONObject()
                .put("type", "fleet_summary")
                .put(
                    "machines",
                    JSONArray().put(
                        JSONObject()
                            .put("nodeId", peerNode)
                            .put("name", "Mac Mini")
                            .put("state", "online")
                            .put("path", "relay"),
                    ),
                )
                .toString(),
        )
        assertEquals(
            true,
            remoteController.uiState.value.presentation is si.goat.mobile.features.threads.detail.ThreadContentPresentation.Ready,
        )

        // 2. Backgrounding (reportVisibility(false) clearing activeThreadIdsByEnv) on offline uncached thread still reloads on reconnect.
        bridge.emitChange(
            NativeClientChange(
                revision = 10L,
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = HUB_ENV,
                socketId = socketId,
                attachmentEpoch = 1L,
                connected = false,
                closeCode = 1006,
            ),
        )
        val bgScopedId = "$HUB_ENV::thr-bg-offline"
        val bgController = si.goat.mobile.features.threads.detail.ThreadFeedController(
            threadId = bgScopedId,
            coreClient = client,
            scope = backgroundScope,
        )
        advanceTimeBy(5_100) // A drop of a moment says nothing.
        assertTrue(bgController.uiState.value.presentation is si.goat.mobile.features.threads.detail.ThreadContentPresentation.Unavailable)
        client.runtime.reportVisibility(false)
        client.runtime.reportVisibility(true)
        client.reconnectNewTaskEnvironment(HUB_ENV)
        val reconnectedSock = bridge.openedManagedSockets.last { it.first == HUB_ENV }.second.socketId
        bridge.emitChange(
            NativeClientChange(
                revision = 11L,
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = HUB_ENV,
                socketId = reconnectedSock,
                attachmentEpoch = 2L,
                connected = true,
            ),
        )
        assertEquals(
            "Backgrounded offline uncached thread must auto-reload on reconnect instead of stranding on Loading",
            true,
            bgController.uiState.value.presentation is si.goat.mobile.features.threads.detail.ThreadContentPresentation.Ready,
        )
        assertTrue(bgController.uiState.value.rows.isNotEmpty())
        // R2-P1-1: zstd negotiation MUST occur before subscribe_thread, and only ONE subscribe_thread for bgScopedId on reconnect.
        val reconnectSubs = bridge.sentSubscriptions.filter {
            it.topic == LiveGoatCoreClient.TOPIC_SUBSCRIBE_THREAD && it.socketId == reconnectedSock && it.paramsJson?.contains("thr-bg-offline") == true
        }
        assertEquals("Reconnect must send exactly one subscribe_thread after zstd (no pre-onHostConnected duplicate)", 1, reconnectSubs.size)
        val zstdIdx = bridge.wireEventLog.indexOfLast { it.startsWith("offer_zstd:$reconnectedSock:") }
        val threadSubIdx = bridge.wireEventLog.indexOfLast { it == "subscribe:${LiveGoatCoreClient.TOPIC_SUBSCRIBE_THREAD}" }
        assertTrue("offer_zstd must precede subscribe_thread on reconnect (log=${bridge.wireEventLog})", zstdIdx in 0 until threadSubIdx)
    }

    @Test
    fun cgate_r2_fastResetWithoutOptionsStartingCancelAndSyncAsyncPopGuard() = runTest(UnconfinedTestDispatcher()) {
        // R2-P2-1: LiveThreadModels resets "Fast" to "Standard" even when modelSelection omits "options" entirely.
        val catalog = LiveGoatCoreClientUsageAndCatalog { 0L }
        val flows = ConcurrentHashMap<String, MutableStateFlow<ThreadDetailSnapshot?>>()
        val models = LiveThreadModels(catalog, flows)
        models.card(
            "$HUB_ENV::thr-fast-omit",
            JSONObject()
                .put("id", "thr-fast-omit")
                .put("appliedSeq", 1L)
                .put(
                    "engine",
                    JSONObject().put(
                        "modelSelection",
                        JSONObject()
                            .put("instanceId", "codex")
                            .put("model", "gpt-5.4")
                            .put("options", JSONArray().put(JSONObject().put("id", "fastMode").put("value", true))),
                    ),
                ),
        )
        assertEquals("Fast", models.current("$HUB_ENV::thr-fast-omit").mode)
        models.card(
            "$HUB_ENV::thr-fast-omit",
            JSONObject()
                .put("id", "thr-fast-omit")
                .put("appliedSeq", 2L)
                .put(
                    "engine",
                    JSONObject().put(
                        "modelSelection",
                        JSONObject().put("instanceId", "codex").put("model", "gpt-5.4"),
                    ),
                ),
        )
        assertEquals("Standard", models.current("$HUB_ENV::thr-fast-omit").mode)

        // R2-P2-2: cancelling a startsRun:true input clears it from startingInputIds.
        val key = "$HUB_ENV::thr-start-cancel"
        si.goat.mobile.features.threads.ServerQueueAndHoldStore.remove(key)
        assertTrue(
            si.goat.mobile.features.threads.ServerQueueAndHoldStore.applyLiveLine(
                key,
                JSONObject().put("seq", 1L).put("type", "input.accepted").put("inputId", "inp-start-1").put("text", "Go").put("startsRun", true),
            ),
        )
        assertTrue("inp-start-1" in si.goat.mobile.features.threads.ServerQueueAndHoldStore.current(key).startingInputIds)
        assertTrue(
            si.goat.mobile.features.threads.ServerQueueAndHoldStore.applyLiveLine(
                key,
                JSONObject().put("seq", 2L).put("type", "input.changed").put("inputId", "inp-start-1").put("cancelled", true),
            ),
        )
        assertFalse("inp-start-1" in si.goat.mobile.features.threads.ServerQueueAndHoldStore.current(key).startingInputIds)

        // R2-P2-3: synchronous failure suppresses paired finish() onDismiss(), while subsequent user cancel pops cleanly.
        var pops = 0
        var lastErr: String? = null
        val syncGuard = si.goat.mobile.features.threads.detail.ThreadModelPickerPopGuard(
            scope = backgroundScope,
            onError = { lastErr = it },
            onPop = { pops += 1 },
        )
        syncGuard.onSelectAction { CoreActionResult.Rejected("Blocked", reason = "reset_preflight_blocker") }
        syncGuard.onDismiss() // paired finish() dismiss immediately after sync failure -> suppressed!
        assertEquals("Paired finish() dismiss after sync failure must not pop", 0, pops)
        assertNotNull(lastErr)
        syncGuard.onDismiss() // user later cancels re-presented sheet -> pops immediately!
        assertEquals("Subsequent user cancel must pop cleanly", 1, pops)

        // Async failure: finish() onDismiss() runs while committing; later user cancel on re-presented sheet pops on first tap!
        var asyncPops = 0
        val gate = kotlinx.coroutines.CompletableDeferred<CoreActionResult>()
        val asyncGuard = si.goat.mobile.features.threads.detail.ThreadModelPickerPopGuard(
            scope = backgroundScope,
            onError = { lastErr = it },
            onPop = { asyncPops += 1 },
        )
        asyncGuard.onSelectAction { gate.await() }
        asyncGuard.onDismiss() // runs while committing == true
        gate.complete(CoreActionResult.Unavailable("Offline"))
        assertEquals(0, asyncPops)
        asyncGuard.onDismiss() // user cancels re-presented sheet -> must pop on FIRST tap!
        assertEquals(1, asyncPops)
    }

    private companion object {
        const val HUB_ENV = "env-mac-studio"
    }
}
