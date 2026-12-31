package si.goat.mobile

import si.goat.mobile.core.ffi.FfiBoundaryMetricsSnapshot
import si.goat.mobile.core.ffi.NativeActivityItemRecord
import si.goat.mobile.core.ffi.NativeChangeBatch
import si.goat.mobile.core.ffi.NativeClientBridge
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.ffi.NativeClientSurface
import si.goat.mobile.core.ffi.NativeLifecycleReport
import si.goat.mobile.core.ffi.NativeOutboxEntryRecord
import si.goat.mobile.core.ffi.NativeOutboxKind
import si.goat.mobile.core.ffi.NativeQuiesceReport
import si.goat.mobile.core.ffi.NativeRpcOutboundFrame
import si.goat.mobile.core.ffi.NativeShellCardRecord
import si.goat.mobile.core.ffi.NativeTrimReport
import si.goat.mobile.features.threads.OutboxStatus
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.ffi.PenOpenSocketRequest
import si.goat.mobile.core.ffi.PenPairingDialRequest
import si.goat.mobile.core.ffi.PenPairingHttpResponse
import si.goat.mobile.core.ffi.PenPairingOpenedRecord
import si.goat.mobile.core.ffi.PenPhoneIdentityRecord
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicInteger

/**
 * Deterministic in-memory [NativeClientBridge] for Robolectric tests covering all 5 real-hub E2E
 * paths, send-first outbox delivery, canonical wire tags, and dual-SQLite quiesce.
 */
internal open class FakeNativeClientBridge : NativeClientBridge {
    data class SentRpc(
        val environmentId: String,
        val method: String,
        val paramsJson: String,
        val clientRequestId: String?,
        val requestId: String,
        val timeoutMs: Long? = null,
    )

    data class SentSubscription(
        val scopeId: String,
        val environmentId: String,
        val topic: String,
        val paramsJson: String?,
        val cursor: String? = null,
        val socketId: String = "",
        val attachmentEpoch: Long = 0L,
    )

    data class OfferedTransportCapabilities(
        val socketId: String,
        val reqId: String,
        val includeZstd: Boolean,
        val includeSchemaBinary: Boolean,
        val includeTerminalBinary: Boolean,
    )

    val sentRpcs = CopyOnWriteArrayList<SentRpc>()
    val sentSubscriptions = CopyOnWriteArrayList<SentSubscription>()
    val unsubscribedIds = CopyOnWriteArrayList<String>()
    val sentRawTextFrames = CopyOnWriteArrayList<Pair<String, String>>()
    val openedManagedSockets = CopyOnWriteArrayList<Pair<String, PenOpenSocketRequest>>()
    val closedSocketIds = CopyOnWriteArrayList<Triple<String, Int, String>>()
    val offeredZstdSockets = CopyOnWriteArrayList<Triple<String, String, Boolean>>()
    val offeredTransportCapabilities = CopyOnWriteArrayList<OfferedTransportCapabilities>()
    val wireEventLog = CopyOnWriteArrayList<String>()
    val closedPairingIds = CopyOnWriteArrayList<String>()
    val outboxReconnectGenerations = CopyOnWriteArrayList<Pair<String, Long>>()
    val outboxTakeReadyGenerations = CopyOnWriteArrayList<Pair<String, Long>>()
    val activeSurfaces = CopyOnWriteArrayList<NativeClientSurface>()
    val shellCards = CopyOnWriteArrayList<NativeShellCardRecord>()
    val activityItems = CopyOnWriteArrayList<NativeActivityItemRecord>()
    val outbox = CopyOnWriteArrayList<NativeOutboxEntryRecord>()
    val queuedChanges = CopyOnWriteArrayList<NativeClientChange>()

    var wakeCallback: ((Long, Long) -> Unit)? = null
    private var registeredInboundFrameListener: ((String, String, String) -> Unit)? = null
    private var registeredInboundBinaryFrameListener: ((String, String, ByteArray) -> Boolean)? = null
    private var registeredSocketCloseDetailListener: ((String, String, Int, String, String?) -> Unit)? = null
    private var registeredSocketOpenPathListener: ((String, String, String) -> Unit)? = null
    var pairPollResponses = ArrayDeque<PenPairingHttpResponse>()
    var pairRequestInterceptor: ((pairingId: String, method: String, path: String) -> PenPairingHttpResponse)? = null
    var rpcResponder: ((SentRpc) -> Pair<Boolean, String>)? = null
    var activeMarkdown: String? = null
    var quiesceCount: Int = 0
    var resumeCount: Int = 0
    var pairOpenCount: Int = 0
    var newIdentityCount: Int = 0
    var pairOpenError: Throwable? = null
    var openManagedSocketError: Throwable? = null
    var identityFromNoiseKeyError: Throwable? = null
    var subscribeError: Throwable? = null
    /** Gives every subscription an id of its own, as the Rust client does. */
    var numbersSubscriptions = false
    /** Runs when a subscription is on its way and nobody knows its id yet. */
    var onSubscribe: (() -> Unit)? = null
    /** Runs while a connection is being set up. */
    var onTransportOffer: (() -> Unit)? = null
    /** Runs when a new connection has taken the place of an older one, before it is set up. */
    var onSocketClosed: (() -> Unit)? = null
    val recordedEpochs = java.util.concurrent.ConcurrentHashMap<Pair<String, String>, Long>()
    var deviceLoginStartHandler: ((noiseKeyB64: String, loginUrl: String, provider: String, deviceName: String) -> String)? = null
    var deviceTokenPollHandler: ((noiseKeyB64: String, loginUrl: String, deviceCode: String) -> String)? = null
    var accountPhoneAdmitHandler: ((dial: PenPairingDialRequest, assertionJson: String, deviceName: String, platform: String) -> String)? = null
    var fetchAccountRoomKeyHandler: ((dial: PenPairingDialRequest) -> String)? = null
    var pairReadFirstFrameHandler: ((dial: PenPairingDialRequest, wsPath: String, timeoutMs: Long) -> String)? = null
    var pushRegisterHandler: ((noiseKeyB64: String, baseUrl: String, accountId: String, deviceId: String, platform: String, pushToken: String, environment: String, entitlement: String) -> Boolean)? = null
    var pushUnregisterHandler: ((noiseKeyB64: String, baseUrl: String, accountId: String, deviceId: String, entitlement: String) -> Unit)? = null
    var metrics: FfiBoundaryMetricsSnapshot = FfiBoundaryMetricsSnapshot(
        rustInternalEventsTotal = 42L,
        ffiCallsTotal = 4L,
        ffiBytesOutTotal = 1024L,
        wakeSignalsTotal = 2L,
        coalescedBatchesTotal = 2L,
        offscreenSuppressedEventsTotal = 38L,
    )

    private val reqSeq = AtomicInteger(1)

    fun emitChange(change: NativeClientChange) {
        queuedChanges.add(change)
        wakeCallback?.invoke(change.revision, queuedChanges.size.toLong())
    }

    fun emitSocketOpenPath(environmentId: String, socketId: String, path: String) {
        registeredSocketOpenPathListener?.invoke(environmentId, socketId, path)
    }

    fun emitInboundFrame(environmentId: String, socketId: String, rawJson: String) {
        val pong = si.goat.mobile.core.ffi.UniFFIPenSocketProxy.buildPongReplyIfPing(rawJson)
        if (pong != null) {
            sentRawTextFrames.add(socketId to pong)
        }
        registeredInboundFrameListener?.invoke(environmentId, socketId, rawJson)
    }

    fun emitInboundBinaryFrame(environmentId: String, socketId: String, payload: ByteArray): Boolean =
        registeredInboundBinaryFrameListener?.invoke(environmentId, socketId, payload) == true

    fun emitCloseDetail(environmentId: String, socketId: String, code: Int, reason: String, refusalReason: String?) {
        registeredSocketCloseDetailListener?.invoke(environmentId, socketId, code, reason, refusalReason)
    }

    override fun subscribeWake(onWake: (Long, Long) -> Unit): Long {
        wakeCallback = onWake
        return 1L
    }

    override fun unsubscribeWake(subscriptionId: Long): Boolean {
        wakeCallback = null
        return true
    }

    override fun drainChanges(byteBudget: Long): NativeChangeBatch {
        val drained = ArrayList(queuedChanges)
        queuedChanges.clear()
        return NativeChangeBatch(
            revision = drained.lastOrNull()?.revision ?: 0L,
            changes = drained,
            hasMore = false,
            approxBytes = drained.size * 64L,
        )
    }

    override fun setActiveSurface(surface: NativeClientSurface, nowMs: Long) {
        activeSurfaces.add(surface)
    }

    override fun activeMarkdownText(): String? = activeMarkdown

    override fun openManagedSocket(environmentId: String, options: PenOpenSocketRequest, nowMs: Long) {
        openedManagedSockets.add(environmentId to options)
        openManagedSocketError?.let { throw it }
    }

    override fun attachSocket(environmentId: String, socketId: String, nowMs: Long): Long =
        recordedEpochs[environmentId to socketId] ?: 1L

    override fun recordedAttachmentEpoch(environmentId: String, socketId: String): Long? =
        recordedEpochs[environmentId to socketId]

    override fun onSocketClosed(
        environmentId: String,
        socketId: String,
        attachmentEpoch: Long,
        closeCode: Int?,
        reason: String,
        nowMs: Long,
    ) = Unit

    override fun closePenSocket(socketId: String, code: Int, reason: String) {
        closedSocketIds.add(Triple(socketId, code, reason))
        onSocketClosed?.invoke()
    }

    override fun offerClientWsZstd(socketId: String, reqId: String, includeSchemaBinary: Boolean): Boolean {
        offeredZstdSockets.add(Triple(socketId, reqId, includeSchemaBinary))
        wireEventLog.add("offer_zstd:$socketId:$includeSchemaBinary")
        return true
    }

    override fun offerTransportCapabilities(
        socketId: String,
        reqId: String,
        includeZstd: Boolean,
        includeSchemaBinary: Boolean,
        includeTerminalBinary: Boolean,
    ): Boolean {
        onTransportOffer?.invoke()
        offeredTransportCapabilities.add(
            OfferedTransportCapabilities(socketId, reqId, includeZstd, includeSchemaBinary, includeTerminalBinary),
        )
        if (includeZstd) {
            offeredZstdSockets.add(Triple(socketId, reqId, includeSchemaBinary))
            wireEventLog.add("offer_zstd:$socketId:$includeSchemaBinary")
        }
        wireEventLog.add("offer_capabilities:$socketId:$includeZstd:$includeSchemaBinary:$includeTerminalBinary")
        return true
    }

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
    ): NativeRpcOutboundFrame {
        val reqId = "req-${reqSeq.getAndIncrement()}"
        val sent = SentRpc(environmentId, method, paramsJson, clientRequestId, reqId, timeoutMs)
        sentRpcs.add(sent)
        val responder = rpcResponder
        if (responder != null) {
            val (ok, json) = responder(sent)
            emitChange(
                NativeClientChange(
                    kind = si.goat.mobile.core.ffi.NativeChangeKind.RPC_RESPONSE_RECEIVED,
                    environmentId = environmentId,
                    requestId = reqId,
                    method = method,
                    ok = ok,
                    resultJson = json,
                    revision = reqSeq.get().toLong(),
                ),
            )
        }
        return NativeRpcOutboundFrame(
            environmentId = environmentId,
            socketId = socketId,
            attachmentEpoch = attachmentEpoch,
            requestId = reqId,
            clientRequestId = clientRequestId,
            subscriptionId = null,
            payloadJson = paramsJson,
        )
    }

    override fun subscribeStream(
        scopeId: String,
        environmentId: String,
        socketId: String,
        attachmentEpoch: Long,
        topic: String,
        paramsJson: String?,
        cursor: String?,
        sendViaPen: Boolean,
    ): NativeRpcOutboundFrame {
        // Mirror Rust host_ws::build_subscribe_value: reject reserved wire keys in params_json!
        if (!paramsJson.isNullOrBlank()) {
            val obj = org.json.JSONObject(paramsJson)
            for (reserved in listOf("type", "subId", "reqId")) {
                require(!obj.has(reserved)) { "subscribe params must not override reserved wire field '$reserved'" }
            }
        }
        subscribeError?.let { throw it }
        wireEventLog.add("subscribe:$topic")
        sentSubscriptions.add(SentSubscription(scopeId, environmentId, topic, paramsJson, cursor, socketId, attachmentEpoch))
        val id = if (numbersSubscriptions) "sub-${sentSubscriptions.size}" else "sub-$scopeId"
        onSubscribe?.invoke()
        return NativeRpcOutboundFrame(
            environmentId = environmentId,
            socketId = socketId,
            attachmentEpoch = attachmentEpoch,
            requestId = null,
            clientRequestId = null,
            subscriptionId = id,
            payloadJson = paramsJson ?: "{}",
        )
    }

    override fun unsubscribeStream(
        socketId: String,
        subscriptionId: String,
        sendViaPen: Boolean,
    ): NativeRpcOutboundFrame? {
        unsubscribedIds.add(subscriptionId)
        val payload = org.json.JSONObject().put("type", "unsubscribe").put("subId", subscriptionId).toString()
        if (sendViaPen) {
            sentRawTextFrames.add(socketId to payload)
        }
        return NativeRpcOutboundFrame(
            environmentId = "",
            socketId = socketId,
            attachmentEpoch = 0L,
            requestId = null,
            clientRequestId = null,
            subscriptionId = subscriptionId,
            payloadJson = payload,
        )
    }

    override fun sendRawTextFrame(socketId: String, payloadJson: String) {
        sentRawTextFrames.add(socketId to payloadJson)
        if (answersLinkQuestions) answerLinkQuestion(socketId, payloadJson)
    }

    /** A computer that is there answers whoever asks. Without this, every connection of a test looks dead after some seconds. */
    @Volatile var answersLinkQuestions = true
    /** It goes away in the end, or a test that leaves its phone connected would never come to rest. */
    private val linkAnswersLeft = java.util.concurrent.atomic.AtomicInteger(200)

    private fun answerLinkQuestion(socketId: String, payloadJson: String) {
        val (subId, environmentId) = LINK_QUESTION.find(payloadJson)?.destructured ?: return
        if (linkAnswersLeft.getAndDecrement() <= 0) return
        registeredInboundFrameListener?.invoke(environmentId, socketId, """{"type":"host_status","subId":"$subId"}""")
    }

    val ingestedRawFrames: MutableList<String> = java.util.concurrent.CopyOnWriteArrayList()

    override fun ingestRawFrame(
        environmentId: String,
        socketId: String,
        attachmentEpoch: Long,
        rawJson: String,
        nowMs: Long,
    ) { ingestedRawFrames += rawJson }

    override fun compiledRelays(): List<String> = PenChannel.DEFAULT_RELEASE_RELAYS

    override fun newPenIdentity(): PenPhoneIdentityRecord {
        newIdentityCount += 1
        val suffix = newIdentityCount.toString().padStart(2, '0')
        return PenPhoneIdentityRecord(
            nodeId = "aaaaaaaaaaaaaaaaaaaaaaaa$suffix",
            noisePubB64 = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA$suffix",
            signPubB64 = "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB$suffix",
            noiseKeyB64 = "CCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCC$suffix",
        )
    }

    override fun identityFromNoiseKey(noiseKeyB64: String): PenPhoneIdentityRecord =
        identityFromNoiseKeyError?.let { throw it } ?: PenPhoneIdentityRecord(
            nodeId = "aaaaaaaaaaaaaaaaaaaaaaaaaa",
            noisePubB64 = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
            signPubB64 = "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB",
            noiseKeyB64 = noiseKeyB64,
        )

    override fun pairOpen(dial: PenPairingDialRequest, inviteSecretB64: String): PenPairingOpenedRecord {
        pairOpenCount += 1
        pairOpenError?.let { throw it }
        return PenPairingOpenedRecord(
            pairingId = "pp-$pairOpenCount",
            code = "482910",
            sasB64 = "sas-b64",
            handshakeHashB64 = "hash-b64",
        )
    }

    override fun pairRequest(
        pairingId: String,
        method: String,
        path: String,
        body: String,
        timeoutMs: Long,
    ): PenPairingHttpResponse =
        pairRequestInterceptor?.invoke(pairingId, method, path)
            ?: pairPollResponses.removeFirstOrNull()
            ?: PenPairingHttpResponse(500, "{}")

    var pairCloseListener: ((String) -> Unit)? = null

    override fun pairClose(pairingId: String) {
        closedPairingIds.add(pairingId)
        pairCloseListener?.invoke(pairingId)
    }

    override fun startDeviceLogin(
        noiseKeyB64: String,
        loginUrl: String,
        provider: String,
        deviceName: String,
        timeoutMs: Long,
    ): String = deviceLoginStartHandler?.invoke(noiseKeyB64, loginUrl, provider, deviceName)
        ?: error("startDeviceLogin handler not configured in FakeNativeClientBridge")

    override fun pollDeviceToken(
        noiseKeyB64: String,
        loginUrl: String,
        deviceCode: String,
        timeoutMs: Long,
    ): String = deviceTokenPollHandler?.invoke(noiseKeyB64, loginUrl, deviceCode)
        ?: error("pollDeviceToken handler not configured in FakeNativeClientBridge")

    override fun requestAccountPhoneAdmit(
        dial: PenPairingDialRequest,
        assertionJson: String,
        deviceName: String,
        platform: String,
    ): String = accountPhoneAdmitHandler?.invoke(dial, assertionJson, deviceName, platform)
        ?: error("requestAccountPhoneAdmit handler not configured in FakeNativeClientBridge")

    override fun fetchAccountRoomKey(dial: PenPairingDialRequest): String =
        fetchAccountRoomKeyHandler?.invoke(dial)
            ?: error("fetchAccountRoomKey handler not configured in FakeNativeClientBridge")

    override fun pairReadFirstFrame(
        dial: PenPairingDialRequest,
        wsPath: String,
        timeoutMs: Long,
    ): String = pairReadFirstFrameHandler?.invoke(dial, wsPath, timeoutMs)
        ?: error("pairReadFirstFrame handler not configured in FakeNativeClientBridge")

    override fun registerPushDevice(
        noiseKeyB64: String,
        baseUrl: String,
        accountId: String,
        deviceId: String,
        platform: String,
        pushToken: String,
        environment: String,
        entitlement: String,
        timeoutMs: Long,
    ): Boolean = pushRegisterHandler?.invoke(noiseKeyB64, baseUrl, accountId, deviceId, platform, pushToken, environment, entitlement)
        ?: false

    override fun unregisterPushDevice(
        noiseKeyB64: String,
        baseUrl: String,
        accountId: String,
        deviceId: String,
        entitlement: String,
        timeoutMs: Long,
    ) {
        pushUnregisterHandler?.invoke(noiseKeyB64, baseUrl, accountId, deviceId, entitlement)
    }

    override fun queryShellCards(environmentId: String?, limit: Int): List<NativeShellCardRecord> =
        shellCards.filter { environmentId == null || it.environmentId == environmentId }.take(limit)

    override fun listActivityItems(nowMs: Long): List<NativeActivityItemRecord> =
        activityItems.toList()

    override fun clearVolatileCache() {
        shellCards.clear()
    }

    override fun enqueueOutboxMessage(
        entryId: String,
        clientRequestId: String,
        environmentId: String,
        threadId: String,
        payloadJson: String,
        nowMs: Long,
        kind: NativeOutboxKind,
    ): Boolean {
        outbox.add(
            NativeOutboxEntryRecord(
                entryId = entryId,
                clientRequestId = clientRequestId,
                environmentId = environmentId,
                threadId = threadId,
                payloadJson = payloadJson,
                status = OutboxStatus.QUEUED,
                kind = kind,
            ),
        )
        return true
    }

    override fun takeReadyOutboxEntries(
        environmentId: String,
        socketGeneration: Long,
        nowMs: Long,
        maxEntries: Int,
    ): List<NativeOutboxEntryRecord> {
        outboxTakeReadyGenerations.add(environmentId to socketGeneration)
        return outbox.filter { it.environmentId == environmentId && it.status == OutboxStatus.QUEUED }.take(maxEntries)
    }

    override fun onOutboxSocketReconnected(
        environmentId: String,
        newSocketGeneration: Long,
        nowMs: Long,
    ): List<NativeOutboxEntryRecord> {
        outboxReconnectGenerations.add(environmentId to newSocketGeneration)
        return outbox.filter { it.environmentId == environmentId }
    }

    override fun ackOutboxDelivered(clientRequestId: String, nowMs: Long) {
        outbox.removeAll { it.clientRequestId == clientRequestId }
    }

    override fun recordOutboxFailure(
        clientRequestId: String,
        socketGeneration: Long,
        error: String,
        permanent: Boolean,
        nowMs: Long,
    ) {
        val idx = outbox.indexOfFirst { it.clientRequestId == clientRequestId }
        if (idx >= 0) {
            outbox[idx] = outbox[idx].copy(
                status = if (permanent) OutboxStatus.FAILED else OutboxStatus.QUEUED,
                lastError = error,
            )
        }
    }

    override fun retryOutboxEntry(entryId: String, nowMs: Long): Boolean {
        val idx = outbox.indexOfFirst { it.entryId == entryId }
        if (idx >= 0) {
            outbox[idx] = outbox[idx].copy(status = OutboxStatus.QUEUED, lastError = null)
            return true
        }
        return false
    }

    override fun cancelOutboxEntry(entryId: String, nowMs: Long): Boolean =
        outbox.removeAll { it.entryId == entryId }

    override fun listOutboxEntries(environmentId: String?): List<NativeOutboxEntryRecord> =
        outbox.filter { environmentId == null || it.environmentId == environmentId }

    override fun willResignActive(nowMs: Long): NativeLifecycleReport = NativeLifecycleReport(1L)

    override fun quiesceAndClose(deadlineMs: Long, nowMs: Long): NativeQuiesceReport {
        quiesceCount += 1
        return NativeQuiesceReport(0, 0, true)
    }

    override fun resumeWrites(nowMs: Long): NativeLifecycleReport {
        resumeCount += 1
        return NativeLifecycleReport(2L)
    }

    override fun trimMemory(keepActiveSurface: Boolean): NativeTrimReport =
        NativeTrimReport(1L, 0, 0, true)

    override fun shutdown(nowMs: Long): NativeQuiesceReport = NativeQuiesceReport(0, 0, true)

    override fun ffiMetrics(): FfiBoundaryMetricsSnapshot = metrics

    override fun canonicalHostWsMethod(method: String): String = method

    override fun setInboundFrameListener(
        listener: ((environmentId: String, socketId: String, rawJson: String) -> Unit)?,
    ) {
        registeredInboundFrameListener = listener
    }

    override fun setInboundBinaryFrameListener(
        listener: ((environmentId: String, socketId: String, payload: ByteArray) -> Boolean)?,
    ) {
        registeredInboundBinaryFrameListener = listener
    }

    override fun setSocketCloseDetailListener(
        listener: ((environmentId: String, socketId: String, code: Int, reason: String, refusalReason: String?) -> Unit)?,
    ) {
        registeredSocketCloseDetailListener = listener
    }

    override fun setSocketOpenPathListener(
        listener: ((environmentId: String, socketId: String, path: String) -> Unit)?,
    ) {
        registeredSocketOpenPathListener = listener
    }
}

private val LINK_QUESTION = Regex("\"subId\":\"((?:link-check|keepalive)-(.+)-\\d+)\"")
