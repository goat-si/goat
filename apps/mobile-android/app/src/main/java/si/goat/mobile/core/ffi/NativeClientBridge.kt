package si.goat.mobile.core.ffi

import si.goat.mobile.core.models.InboxBucket
import si.goat.mobile.core.models.InboxItemKind
import si.goat.mobile.features.threads.OutboxStatus

/**
 * Pure-Kotlin seam over Rust `M1-INT` `NativeClientHandle` + `PenPairingService` + subsystem
 * handles (`WorkspaceHandle`, `CacheShellHandle`, `ComposerOutboxHandle`, `HostRpcClientHandle`).
 *
 * Isolates `:app` from generated `expo.modules.goatpenrs.core.*` UniFFI classes so JVM unit tests
 * run deterministically without compiled `.so` libraries while real APKs bind the full Megazord
 * Rust zero-ping-pong pipeline.
 */
data class FfiBoundaryMetricsSnapshot(
    val rustInternalEventsTotal: Long = 0L,
    val ffiCallsTotal: Long = 0L,
    val ffiBytesOutTotal: Long = 0L,
    val wakeSignalsTotal: Long = 0L,
    val coalescedBatchesTotal: Long = 0L,
    val offscreenSuppressedEventsTotal: Long = 0L,
)

enum class NativeChangeKind {
    VISIBLE_THREAD_DELTA,
    INBOX_SUMMARY_UPDATED,
    WORKSPACE_INVALIDATED,
    SOCKET_STATE_CHANGED,
    RPC_RESPONSE_RECEIVED,
    RPC_PROGRESS_RECEIVED,
    OUTBOX_DELIVERED,
    RESYNC_REQUESTED,
    UNKNOWN,
}

data class NativeClientChange(
    val kind: NativeChangeKind,
    val environmentId: String = "",
    val threadId: String = "",
    val itemId: String = "",
    val requestId: String = "",
    val clientRequestId: String = "",
    val socketId: String = "",
    val attachmentEpoch: Long = 0L,
    val connected: Boolean = false,
    val closeCode: Int? = null,
    val method: String = "",
    val ok: Boolean = true,
    val resultJson: String? = null,
    val errorCode: Long? = null,
    val errorCodeText: String? = null,
    val errorMessage: String? = null,
    val text: String = "",
    val isFinal: Boolean = false,
    val streamKind: String? = null,
    val replace: Boolean = false,
    val machineNodeId: String? = null,
    val needsYouCount: Int = 0,
    val runningCount: Int = 0,
    val unreadDoneCount: Int = 0,
    val totalUnreadCount: Int = 0,
    val revision: Long = 0L,
) {
    /** Effective string error code: prefers string [errorCodeText] from Rust FFI, else [errorCode]. */
    val effectiveErrorCode: String?
        get() = errorCodeText?.takeIf { it.isNotBlank() } ?: errorCode?.toString()
}

data class NativeChangeBatch(
    val revision: Long,
    val changes: List<NativeClientChange>,
    val hasMore: Boolean,
    val approxBytes: Long,
)

data class NativeQuiesceReport(
    val totalOpenConnectionsAfter: Int,
    val totalActiveTransactionsAfter: Int,
    val safeToSuspend: Boolean,
)

data class NativeLifecycleReport(
    val lifecycleGeneration: Long,
)

data class NativeTrimReport(
    val engineScopes: Long,
    val evictedSessions: Int,
    val evictedMarkdownSessions: Int,
    val conversationsTrimmed: Boolean,
)

data class NativeRpcOutboundFrame(
    val environmentId: String,
    val socketId: String,
    val attachmentEpoch: Long,
    val requestId: String?,
    val clientRequestId: String?,
    val subscriptionId: String?,
    val payloadJson: String,
)

sealed interface NativeClientSurface {
    data object Workspace : NativeClientSurface
    data object Background : NativeClientSurface
    data class Thread(val environmentId: String, val threadId: String) : NativeClientSurface
    data class Review(val environmentId: String, val threadId: String) : NativeClientSurface
    data class Terminal(val environmentId: String, val threadId: String, val sessionId: String) : NativeClientSurface
    data class Bot(val environmentId: String, val botId: String) : NativeClientSurface
}

data class PenOpenSocketRequest(
    val socketId: String,
    val generation: Long,
    val nodeId: String,
    val remoteNoisePubB64: String,
    val localNoiseKeyB64: String,
    val localSignKeyB64: String,
    val relays: List<String>,
    val fallbackRelays: List<String>,
    val direct: List<String>,
    val service: String = "goat2",
    val wsPath: String = "/ws",
    val timeoutMs: Long = 30_000L,
)

data class PenPhoneIdentityRecord(
    val nodeId: String,
    val noisePubB64: String,
    val signPubB64: String,
    val noiseKeyB64: String,
)

data class PenPairingDialRequest(
    val nodeId: String,
    val remoteNoisePubB64: String,
    val localNoiseKeyB64: String,
    val relays: List<String>,
    val direct: List<String>,
    val service: String = "goat2",
    val timeoutMs: Long = 30_000L,
)

data class PenPairingOpenedRecord(
    val pairingId: String,
    val code: String,
    val sasB64: String,
    val handshakeHashB64: String,
)

data class PenPairingHttpResponse(
    val status: Int,
    val body: String,
)

data class NativeShellCardRecord(
    val environmentId: String,
    val threadId: String,
    val title: String,
    val subtitle: String,
    val projectId: String,
    val status: String,
    val owned: Boolean,
    val unreadCount: Int,
    val sortTsMs: Long,
)

enum class NativeOutboxKind {
    THREAD_MESSAGE,
    OFFLINE_APPROVAL,
}

data class NativeOutboxEntryRecord(
    val entryId: String,
    val clientRequestId: String,
    val environmentId: String,
    val threadId: String,
    val payloadJson: String,
    val status: OutboxStatus,
    val kind: NativeOutboxKind = NativeOutboxKind.THREAD_MESSAGE,
    val lastError: String? = null,
)

data class NativeActivityItemRecord(
    val environmentId: String,
    val itemId: String,
    val title: String,
    val bucket: InboxBucket,
    val kind: InboxItemKind,
    val requiresAction: Boolean,
    val isUnread: Boolean,
    val lastActivityAtMs: Long,
)

interface NativeClientBridge {
    fun subscribeWake(onWake: (revision: Long, pendingChanges: Long) -> Unit): Long

    fun unsubscribeWake(subscriptionId: Long): Boolean

    fun drainChanges(byteBudget: Long = 0L): NativeChangeBatch

    fun setActiveSurface(surface: NativeClientSurface, nowMs: Long)

    fun activeMarkdownText(): String?

    fun openManagedSocket(environmentId: String, options: PenOpenSocketRequest, nowMs: Long)

    fun attachSocket(environmentId: String, socketId: String, nowMs: Long): Long

    /** Returns the latest Rust `attachSocket` epoch recorded for `(environmentId, socketId)`, if known. */
    fun recordedAttachmentEpoch(environmentId: String, socketId: String): Long? = null

    fun onSocketClosed(
        environmentId: String,
        socketId: String,
        attachmentEpoch: Long,
        closeCode: Int?,
        reason: String,
        nowMs: Long,
    )

    fun closePenSocket(socketId: String, code: Int = 1000, reason: String = "client_close")

    /**
     * Clears the "revoked" mark the native client sets on a host after any 4401 close; while it is set, no new
     * socket of that host attaches. Call it before a permitted dial. Returns true when a mark was cleared.
     */
    fun clearHostRevocation(environmentId: String): Boolean = false

    /**
     * Negotiates `client_ws.zstd/1` (+ pinned dictionary) compression on an open machine Pen socket
     * via Rust `PenTransportManager.offerClientWsZstd`. Returns `true` when queued.
     */
    fun offerClientWsZstd(
        socketId: String,
        reqId: String,
        includeSchemaBinary: Boolean = false,
    ): Boolean = false

    /**
     * Negotiates combined transport capabilities (`client_ws.zstd/1`, optional schema binary, and
     * `terminal_ws.binary/1` T1 PTY framing) on an open machine Pen socket via Rust
     * `PenTransportManager.offerTransportCapabilities`. Returns `true` when queued.
     */
    fun offerTransportCapabilities(
        socketId: String,
        reqId: String,
        includeZstd: Boolean = true,
        includeSchemaBinary: Boolean = false,
        includeTerminalBinary: Boolean = true,
    ): Boolean = if (includeZstd) offerClientWsZstd(socketId, reqId, includeSchemaBinary) else false

    /**
     * [offerTransportCapabilities] with `client-ping/1` where the library knows it: the computer then answers [sendClientPing]. Sends
     * nothing over a managed socket, whose own first offer has it.
     */
    fun offerTransportCapabilitiesWithPing(
        socketId: String,
        reqId: String,
        includeZstd: Boolean = true,
        includeSchemaBinary: Boolean = false,
        includeTerminalBinary: Boolean = true,
        includeClientPing: Boolean = true,
    ): Boolean = offerTransportCapabilities(socketId, reqId, includeZstd, includeSchemaBinary, includeTerminalBinary)

    /** Whether the computer at the other end of [socketId] agreed to answer [sendClientPing]. */
    fun isClientPingGranted(socketId: String): Boolean = false

    /** Sends a `client_ping` and returns the number its `client_pong` carries, or null when it was not sent. */
    fun sendClientPing(socketId: String): Long? = null

    /** The phone is on another network: what was learned about the direct addresses of the computers no longer holds. */
    fun noteNetworkChanged() = Unit

    /** What the transport sees of [socketId] below the frames, or null when the library does not say. */
    fun socketLinkHealth(socketId: String): si.goat.mobile.core.transport.SocketLinkHealth? = null

    fun sendRpcRequest(
        environmentId: String,
        method: String,
        paramsJson: String,
        socketId: String,
        attachmentEpoch: Long,
        clientRequestId: String? = null,
        timeoutMs: Long? = null,
        sendViaPen: Boolean = true,
        nowMs: Long,
    ): NativeRpcOutboundFrame

    fun cancelRpcRequest(requestId: String): Boolean = false

    fun subscribeStream(
        scopeId: String,
        environmentId: String,
        socketId: String,
        attachmentEpoch: Long,
        topic: String,
        paramsJson: String? = null,
        cursor: String? = null,
        sendViaPen: Boolean = true,
    ): NativeRpcOutboundFrame

    fun unsubscribeStream(
        socketId: String,
        subscriptionId: String,
        sendViaPen: Boolean = true,
    ): NativeRpcOutboundFrame? = null

    fun sendRawTextFrame(socketId: String, payloadJson: String)

    fun ingestRawFrame(
        environmentId: String,
        socketId: String,
        attachmentEpoch: Long,
        rawJson: String,
        nowMs: Long,
    )

    // Pen Pairing (Path 1: real MacBook Pro hub Noise IKpsk2 pairing)
    fun compiledRelays(): List<String>

    fun newPenIdentity(): PenPhoneIdentityRecord

    fun identityFromNoiseKey(noiseKeyB64: String): PenPhoneIdentityRecord

    fun pairOpen(dial: PenPairingDialRequest, inviteSecretB64: String): PenPairingOpenedRecord

    fun pairRequest(
        pairingId: String,
        method: String,
        path: String,
        body: String,
        timeoutMs: Long = 25_000L,
    ): PenPairingHttpResponse

    fun pairClose(pairingId: String)

    // Pen Cloud Auth & Push Gateway (backed by Rust PenPairingService UniFFI)
    fun startDeviceLogin(
        noiseKeyB64: String,
        loginUrl: String,
        provider: String,
        deviceName: String,
        timeoutMs: Long = 15_000L,
    ): String = throw UnsupportedOperationException("PenPairingService.startDeviceLogin unavailable")

    fun pollDeviceToken(
        noiseKeyB64: String,
        loginUrl: String,
        deviceCode: String,
        timeoutMs: Long = 15_000L,
    ): String = throw UnsupportedOperationException("PenPairingService.pollDeviceToken unavailable")

    fun requestAccountPhoneAdmit(
        dial: PenPairingDialRequest,
        assertionJson: String,
        deviceName: String,
        platform: String = "android",
    ): String = throw UnsupportedOperationException("PenPairingService.requestAccountPhoneAdmit unavailable")

    fun fetchAccountRoomKey(
        dial: PenPairingDialRequest,
    ): String = throw UnsupportedOperationException("PenPairingService.fetchAccountRoomKey unavailable")

    fun pairReadFirstFrame(
        dial: PenPairingDialRequest,
        wsPath: String = "/ws",
        timeoutMs: Long = 10_000L,
    ): String = throw UnsupportedOperationException("PenPairingService.pairReadFirstFrame unavailable")

    fun registerPushDevice(
        noiseKeyB64: String,
        baseUrl: String,
        accountId: String,
        deviceId: String,
        platform: String,
        pushToken: String,
        environment: String,
        entitlement: String,
        timeoutMs: Long = 15_000L,
    ): Boolean = throw UnsupportedOperationException("PenPairingService.registerPushDevice unavailable")

    fun unregisterPushDevice(
        noiseKeyB64: String,
        baseUrl: String,
        accountId: String,
        deviceId: String,
        entitlement: String,
        timeoutMs: Long = 15_000L,
    ): Unit = throw UnsupportedOperationException("PenPairingService.unregisterPushDevice unavailable")

    // Hot-shell, Workspace & Priority Inbox projections (Paths 2 & 5)
    fun queryShellCards(environmentId: String? = null, limit: Int = 100): List<NativeShellCardRecord>

    fun listActivityItems(nowMs: Long): List<NativeActivityItemRecord>

    fun clearVolatileCache()

    // Send-first Rust Composer Outbox (Path 4)
    fun enqueueOutboxMessage(
        entryId: String,
        clientRequestId: String,
        environmentId: String,
        threadId: String,
        payloadJson: String,
        nowMs: Long,
        kind: NativeOutboxKind = NativeOutboxKind.THREAD_MESSAGE,
    ): Boolean

    fun takeReadyOutboxEntries(
        environmentId: String,
        socketGeneration: Long,
        nowMs: Long,
        maxEntries: Int = 32,
    ): List<NativeOutboxEntryRecord>

    fun onOutboxSocketReconnected(
        environmentId: String,
        newSocketGeneration: Long,
        nowMs: Long,
    ): List<NativeOutboxEntryRecord>

    fun ackOutboxDelivered(clientRequestId: String, nowMs: Long)

    fun recordOutboxFailure(
        clientRequestId: String,
        socketGeneration: Long,
        error: String,
        permanent: Boolean,
        nowMs: Long,
    )

    fun retryOutboxEntry(entryId: String, nowMs: Long): Boolean

    /** When the next deferred message of this host may be tried again; null when none waits. */
    fun nextOutboxRetryDeadlineMs(environmentId: String): Long? = null

    fun cancelOutboxEntry(entryId: String, nowMs: Long): Boolean

    fun listOutboxEntries(environmentId: String? = null): List<NativeOutboxEntryRecord>

    // Dual-SQLite 0xdead10cc lifecycle & FFI telemetry
    fun willResignActive(nowMs: Long): NativeLifecycleReport

    fun quiesceAndClose(deadlineMs: Long, nowMs: Long): NativeQuiesceReport

    fun resumeWrites(nowMs: Long): NativeLifecycleReport

    fun trimMemory(keepActiveSurface: Boolean): NativeTrimReport

    fun shutdown(nowMs: Long): NativeQuiesceReport

    fun ffiMetrics(): FfiBoundaryMetricsSnapshot

    fun canonicalHostWsMethod(method: String): String

    /**
     * Optional observer notified on every raw UTF-8 JSON host frame received over a managed Pen
     * WebSocket (after Rust `ingestRawFrame` runs) so real `HostFrame` streams (`cards`, `inbox`,
     * `thread_event`, `phone_hello`) project cleanly alongside Rust RPC/markdown ingestion.
     */
    fun setInboundFrameListener(
        listener: ((environmentId: String, socketId: String, rawJson: String) -> Unit)?,
    ) {}

    /**
     * Optional observer notified on raw inbound binary WebSocket frames (such as `terminal_ws.binary/1`
     * T1 PTY output). Returning `true` consumes the frame so it is not decoded as UTF-8 JSON.
     */
    fun setInboundBinaryFrameListener(
        listener: ((environmentId: String, socketId: String, payload: ByteArray) -> Boolean)?,
    ) {}

    /**
     * Optional observer receiving terminal Pen close diagnostics (including authenticated Noise
     * `refusalReason` such as `"unlisted"` / `"unregistered"`).
     */
    fun setSocketCloseDetailListener(
        listener: ((environmentId: String, socketId: String, code: Int, reason: String, refusalReason: String?) -> Unit)?,
    ) {}

    /**
     * Optional observer receiving the observed Pen transport path (`"DIRECT"`, `"RELAY"`, `"UNKNOWN"`)
     * when a managed Pen socket opens.
     */
    fun setSocketOpenPathListener(
        listener: ((environmentId: String, socketId: String, path: String) -> Unit)?,
    ) {}
}
