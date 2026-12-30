package si.goat.mobile.core.ffi

import si.goat.mobile.core.models.GoatCoreLog
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.core.storage.SQLiteCatalogMetadataProvider
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.transport.SocketLinkHealth
import java.io.File
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.Executor
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors
import java.util.concurrent.RejectedExecutionException
import java.util.concurrent.ThreadFactory
import java.util.concurrent.atomic.AtomicInteger

/**
 * Live `M1-INT` + Wave 18-A UniFFI [NativeClientBridge] binding directly to Rust `NativeClientHandle`
 * and `PenPairingService` via compile-time [NativeClientFfiSession] (zero reflection, R8-safe).
 */
class UniFFINativeClientBridge internal constructor(
    private val session: NativeClientFfiSession,
    internal val directHintsPath: String? = null,
) : NativeClientBridge {

    internal val rawHandle: Any? get() = session.rawHandle
    internal val conversationCache: Any? get() = session.conversationCacheHandle
    internal val shellCache: Any? get() = session.shellCacheHandle
    internal val penTransport: Any? get() = session.penTransportHandle
    internal val rpc: Any? get() = session.rpcHandle
    internal val composerOutbox: Any? get() = session.composerOutboxHandle
    internal val notesStore: Any? get() = session.notesHandle
    internal val cardIndexes: Any? get() = session.cardIndexesHandle
    internal val threadSession: Any? get() = session.threadSessionHandle

    internal val shellCacheBackend: RustShellCacheBackend? get() = session.shellCacheBackend
    internal val composerDraftsBackend: RustComposerDraftsBackend? get() = session.composerDraftsBackend
    internal val conversationCacheBackend: RustConversationCacheBackend? get() = session.conversationCacheBackend
    internal fun openNotesStoreBackend(forceShellReopen: Boolean): Pair<RustNotesStoreBackend, Boolean>? =
        session.openNotesStoreBackend(forceShellReopen)

    private val callbackPool: ExecutorService = Executors.newFixedThreadPool(
        Runtime.getRuntime().availableProcessors().coerceIn(4, 8),
        object : ThreadFactory {
            private val n = AtomicInteger(1)
            override fun newThread(task: Runnable): Thread =
                Thread(task, "goat-pen-callback-${n.getAndIncrement()}").apply { isDaemon = true }
        },
    )
    private val wakeCallbackExecutor: Executor = UniFFIPenSocketProxy.PerKeySerializingExecutor(callbackPool)
    private val socketCallbackExecutors = ConcurrentHashMap<String, UniFFIPenSocketProxy.PerKeySerializingExecutor>()
    private val attachmentEpochsBySocket = ConcurrentHashMap<Pair<String, String>, Long>()
    private val zstdOfferLock = Any()
    private val offeredZstdSockets = HashSet<String>()
    private val offeredCapabilityKeys = HashSet<String>()
    /** Sockets Rust opened and offers everything on by itself, `client-ping/1` too. It refuses a second offer. */
    private val managedSockets = ConcurrentHashMap.newKeySet<String>()

    @Volatile private var inboundFrameListener: ((String, String, String) -> Unit)? = null
    @Volatile private var inboundBinaryFrameListener: ((String, String, ByteArray) -> Boolean)? = null
    @Volatile private var socketCloseDetailListener: ((String, String, Int, String, String?) -> Unit)? = null
    @Volatile private var socketOpenPathListener: ((String, String, String) -> Unit)? = null

    internal fun recordAttachmentEpoch(environmentId: String, socketId: String, epoch: Long) {
        if (environmentId.isNotBlank() && socketId.isNotBlank() && epoch > 0L) {
            attachmentEpochsBySocket.merge(environmentId to socketId, epoch, ::maxOf)
        }
    }

    override fun recordedAttachmentEpoch(environmentId: String, socketId: String): Long? =
        if (environmentId.isBlank() || socketId.isBlank()) null else attachmentEpochsBySocket[environmentId to socketId]

    private fun resolveEffectiveEpoch(environmentId: String, socketId: String, incomingEpoch: Long): Long =
        maxOf(incomingEpoch, recordedAttachmentEpoch(environmentId, socketId) ?: 0L)

    private fun socketCallbackExecutor(environmentId: String): UniFFIPenSocketProxy.PerKeySerializingExecutor =
        socketCallbackExecutors.computeIfAbsent(environmentId) { UniFFIPenSocketProxy.PerKeySerializingExecutor(callbackPool) }

    override fun setInboundFrameListener(listener: ((String, String, String) -> Unit)?) { inboundFrameListener = listener }
    override fun setInboundBinaryFrameListener(listener: ((String, String, ByteArray) -> Boolean)?) { inboundBinaryFrameListener = listener }
    override fun setSocketCloseDetailListener(listener: ((String, String, Int, String, String?) -> Unit)?) { socketCloseDetailListener = listener }
    override fun setSocketOpenPathListener(listener: ((String, String, String) -> Unit)?) { socketOpenPathListener = listener }

    override fun subscribeWake(onWake: (revision: Long, pendingChanges: Long) -> Unit): Long =
        session.subscribeWake(wakeCallbackExecutor, onWake)
    override fun unsubscribeWake(subscriptionId: Long): Boolean = session.unsubscribeWake(subscriptionId)
    override fun drainChanges(byteBudget: Long): NativeChangeBatch = session.drainChanges(byteBudget)
    override fun setActiveSurface(surface: NativeClientSurface, nowMs: Long) = session.setActiveSurface(surface, nowMs)
    override fun activeMarkdownText(): String? = session.activeMarkdownText()
    internal fun activeMarkdownSnapshotForThread(environmentId: String, threadId: String): String? =
        session.activeMarkdownTextForThread(environmentId, threadId)
    fun shellSummary(): NativeShellSummaryRecord? = session.shellSummary()

    // ---- Wave 18-A: Managed Socket Info, SQLite v3 ShellStore & Unbounded Cursor KV ----

    internal fun managedSocketInfo(socketId: String): RustManagedSocketInfo? = session.managedSocketInfo(socketId)
    internal fun queryRootCardsPage(
        query: RustRootCardsPageQuery = DirectNativeClientUniFfi.defaultRootCardsPageQuery() ?: RustRootCardsPageQuery(),
    ): RustShellCardsPage? = session.queryRootCardsPage(query)
    internal fun shellSummaryCounts(): RustShellSummaryCounts? = session.shellSummaryCounts()
    internal fun hydrateCardIndexes(): Long? = session.hydrateCardIndexes()
    internal fun getCardSyncCursor(environmentId: String): String? =
        if (environmentId.isBlank()) null else session.getCardSyncCursor(environmentId)
    internal fun setCardSyncCursor(environmentId: String, cursor: String): Boolean =
        environmentId.isNotBlank() && cursor.isNotBlank() && session.setCardSyncCursor(environmentId, cursor)
    internal fun clearCardSyncCursor(environmentId: String): Boolean =
        environmentId.isNotBlank() && session.clearCardSyncCursor(environmentId)

    fun runLegacyShellImportIfNeeded(
        sources: SQLiteCatalogMetadataProvider.LegacyImportDescriptor,
        nowMs: Long = System.currentTimeMillis(),
    ): Boolean {
        val backend = session.shellCacheBackend ?: return false
        return try {
            SQLiteCatalogMetadataProvider.runLegacyImportOnShellCache(backend, sources, nowMs)
        } catch (err: Throwable) {
            GoatCoreLog.w("Legacy shell import deferred/failed: ${err.message ?: err::class.java.simpleName}")
            false
        }
    }

    override fun openManagedSocket(environmentId: String, options: PenOpenSocketRequest, nowMs: Long) {
        val isSpeechRoute = options.wsPath.trim().startsWith("/ws/speech")
        val managedOptions = (DirectNativeClientUniFfi.defaultManagedSocketOptions() ?: RustManagedSocketOptions()).copy(
            passthroughMode = RustManagedPassthroughMode.ALL_NON_PING,
            includeSchemaBinary = false,
            autoReplyPing = true,
        )
        // Pure-JVM passthrough coalescer/barrier (zero Rust re-entry on JNA/Tokio callback thread):
        // preserves card_changed -> cards_changed batching (<=256), local/remote cards_reset barriers,
        // bot_* priority, and closedSockets fencing while Rust owns attach/ingest/ping/close.
        val passthroughDispatcher = UniFFIPenSocketProxy.Dispatcher(
            environmentId = environmentId,
            callbackExecutor = socketCallbackExecutor(environmentId),
            onAttach = { socketId, _ -> recordedAttachmentEpoch(environmentId, socketId) ?: 0L },
            onIngest = { _, _, _, _ -> },
            onSendRaw = { _, _ -> },
            onClosed = { socketId, _, code, reason, refusalReason, _ ->
                socketCloseDetailListener?.invoke(environmentId, socketId, code, reason, refusalReason)
            },
            onInboundFrame = { socketId, text -> inboundFrameListener?.invoke(environmentId, socketId, text) },
            onOpenPath = { socketId, path -> socketOpenPathListener?.invoke(environmentId, socketId, path) },
            onOfferZstd = null,
        )
        val listener = object : RustManagedSocketListener {
            override fun onOpen(event: RustManagedSocketOpenEvent) {
                recordAttachmentEpoch(event.environmentId, event.socketId, event.attachmentEpoch)
                if (!isSpeechRoute && event.socketId.isNotBlank()) {
                    synchronized(zstdOfferLock) { offeredZstdSockets.add(event.socketId) }
                }
                passthroughDispatcher.onOpen(event.socketId, event.path)
            }

            override fun onClose(event: RustManagedSocketCloseEvent) {
                attachmentEpochsBySocket.remove(event.environmentId to event.socketId)
                clearOfferedSocketState(event.socketId)
                passthroughDispatcher.onClose(event.socketId, event.code, event.reason, event.clean, event.refusalReason, event.error)
            }

            override fun onPassthroughFrame(frame: RustManagedPassthroughFrame) {
                passthroughDispatcher.onTextFrame(frame.socketId, frame.rawJson)
            }
        }
        managedSockets.add(options.socketId) // It can be open before the call returns.
        val isManaged = try {
            session.openManagedSocketWithOptions(environmentId, options, managedOptions, listener, nowMs)
        } catch (error: Throwable) {
            managedSockets.remove(options.socketId)
            throw error
        }
        if (isManaged) return
        managedSockets.remove(options.socketId)
        val dispatcher = UniFFIPenSocketProxy.Dispatcher(
            environmentId = environmentId,
            callbackExecutor = socketCallbackExecutor(environmentId),
            onAttach = { socketId, tsMs -> attachSocket(environmentId, socketId, tsMs) },
            onIngest = { socketId, epoch, text, tsMs -> ingestRawFrame(environmentId, socketId, epoch, text, tsMs) },
            onSendRaw = { socketId, payloadJson -> sendRawTextFrame(socketId, payloadJson) },
            onClosed = { socketId, epoch, code, reason, refusalReason, tsMs ->
                socketCloseDetailListener?.invoke(environmentId, socketId, code, reason, refusalReason)
                onSocketClosed(environmentId, socketId, epoch, code, reason, tsMs)
            },
            onInboundFrame = { socketId, text -> inboundFrameListener?.invoke(environmentId, socketId, text) },
            onInboundBinaryFrame = { socketId, data -> inboundBinaryFrameListener?.invoke(environmentId, socketId, data) == true },
            onOpenPath = { socketId, path -> socketOpenPathListener?.invoke(environmentId, socketId, path) },
            onOfferZstd = if (isSpeechRoute) null else { sid ->
                offerTransportCapabilitiesWithPing(sid, "transport-$sid")
            },
        )
        session.openPenSocket(environmentId, options, dispatcher, nowMs)
    }

    override fun attachSocket(environmentId: String, socketId: String, nowMs: Long): Long =
        session.attachSocket(environmentId, socketId, nowMs).also { recordAttachmentEpoch(environmentId, socketId, it) }

    override fun onSocketClosed(environmentId: String, socketId: String, attachmentEpoch: Long, closeCode: Int?, reason: String, nowMs: Long) {
        try {
            session.onSocketClosed(environmentId, socketId, resolveEffectiveEpoch(environmentId, socketId, attachmentEpoch), closeCode, reason, nowMs)
        } finally {
            attachmentEpochsBySocket.remove(environmentId to socketId)
            clearOfferedSocketState(socketId)
        }
    }

    override fun closePenSocket(socketId: String, code: Int, reason: String) {
        clearOfferedSocketState(socketId)
        session.closePenSocket(socketId, code, reason)
    }

    override fun clearHostRevocation(environmentId: String): Boolean = session.clearHostRevocation(environmentId)

    private fun clearOfferedSocketState(socketId: String) {
        managedSockets.remove(socketId)
        synchronized(zstdOfferLock) {
            offeredZstdSockets.remove(socketId)
            offeredCapabilityKeys.removeAll { it.startsWith("$socketId|") }
        }
    }

    override fun offerClientWsZstd(socketId: String, reqId: String, includeSchemaBinary: Boolean): Boolean {
        if (socketId.isBlank() || reqId.isBlank()) return false
        synchronized(zstdOfferLock) {
            if (socketId in offeredZstdSockets) return true
            val transport = penTransport ?: return false
            val offered = runCatching { DirectNativeClientListenersUniFfi.offerClientWsZstd(transport, socketId, reqId, includeSchemaBinary) }
                .onFailure { GoatCoreLog.w("client_ws.zstd/1 offer unavailable socketId=$socketId: ${it.message}") }
                .getOrDefault(false)
            if (offered) offeredZstdSockets.add(socketId)
            return offered
        }
    }

    override fun offerTransportCapabilities(
        socketId: String,
        reqId: String,
        includeZstd: Boolean,
        includeSchemaBinary: Boolean,
        includeTerminalBinary: Boolean,
    ): Boolean = offerTransportCapabilitiesWithPing(socketId, reqId, includeZstd, includeSchemaBinary, includeTerminalBinary, includeClientPing = false)

    override fun isClientPingGranted(socketId: String): Boolean = DirectLinkHealthUniFfi.isClientPingGranted(penTransport, socketId)
    override fun sendClientPing(socketId: String): Long? = DirectLinkHealthUniFfi.sendClientPing(penTransport, socketId)
    override fun noteNetworkChanged() { penTransport?.let(DirectNativeClientListenersUniFfi::noteNetworkChanged) }
    override fun socketLinkHealth(socketId: String): SocketLinkHealth? = DirectLinkHealthUniFfi.socketLinkHealth(penTransport, socketId)

    override fun offerTransportCapabilitiesWithPing(
        socketId: String,
        reqId: String,
        includeZstd: Boolean,
        includeSchemaBinary: Boolean,
        includeTerminalBinary: Boolean,
        includeClientPing: Boolean,
    ): Boolean {
        if (socketId.isBlank() || reqId.isBlank()) return false
        if (socketId in managedSockets) return true
        val capKey = "$socketId|$includeZstd|$includeSchemaBinary|$includeTerminalBinary"
        synchronized(zstdOfferLock) {
            if (capKey in offeredCapabilityKeys) return true
            val transport = penTransport ?: return false
            val offered = runCatching {
                (if (includeClientPing) DirectLinkHealthUniFfi.offerTransportCapabilitiesWithPing(
                    transport, socketId, reqId, includeZstd, includeSchemaBinary, includeTerminalBinary, includeClientPing = true,
                ) else null) ?: DirectWave19BinaryWsAndPushUniFfi.offerTransportCapabilities(
                    transport, socketId, reqId, includeZstd, includeSchemaBinary, includeTerminalBinary,
                )
            }.onFailure { GoatCoreLog.w("transport capabilities offer unavailable socketId=$socketId: ${it.message}") }
                .getOrDefault(false)
            if (offered) {
                offeredCapabilityKeys.add(capKey)
                if (includeZstd) offeredZstdSockets.add(socketId)
                return true
            }
        }
        return if (includeZstd) offerClientWsZstd(socketId, reqId, includeSchemaBinary) else false
    }

    override fun sendRpcRequest(
        environmentId: String, method: String, paramsJson: String, socketId: String, attachmentEpoch: Long,
        clientRequestId: String?, timeoutMs: Long?, sendViaPen: Boolean, nowMs: Long,
    ): NativeRpcOutboundFrame = session.sendRpcRequest(
        environmentId, method, paramsJson, socketId, resolveEffectiveEpoch(environmentId, socketId, attachmentEpoch),
        clientRequestId, timeoutMs, sendViaPen, nowMs,
    )

    override fun cancelRpcRequest(requestId: String): Boolean = session.cancelRpcRequest(requestId)

    override fun subscribeStream(
        scopeId: String, environmentId: String, socketId: String, attachmentEpoch: Long,
        topic: String, paramsJson: String?, cursor: String?, sendViaPen: Boolean,
    ): NativeRpcOutboundFrame = session.subscribeStream(
        RpcScopeIdCompactor.compact(scopeId), environmentId, socketId, resolveEffectiveEpoch(environmentId, socketId, attachmentEpoch),
        topic, paramsJson, cursor, sendViaPen,
    )

    override fun unsubscribeStream(socketId: String, subscriptionId: String, sendViaPen: Boolean): NativeRpcOutboundFrame? =
        session.unsubscribeStream(socketId, subscriptionId, sendViaPen)

    override fun sendRawTextFrame(socketId: String, payloadJson: String) {
        if (!session.sendManagedText(socketId, payloadJson)) session.sendRawTextFrame(socketId, payloadJson)
    }

    override fun ingestRawFrame(environmentId: String, socketId: String, attachmentEpoch: Long, rawJson: String, nowMs: Long) =
        session.ingestRawFrame(environmentId, socketId, resolveEffectiveEpoch(environmentId, socketId, attachmentEpoch), rawJson, nowMs)

    override fun compiledRelays() = session.compiledRelays()
    override fun newPenIdentity() = session.newPenIdentity()
    override fun identityFromNoiseKey(noiseKeyB64: String) = session.identityFromNoiseKey(noiseKeyB64)
    override fun pairOpen(dial: PenPairingDialRequest, inviteSecretB64: String) = session.pairOpen(dial, inviteSecretB64)
    override fun pairRequest(pairingId: String, method: String, path: String, body: String, timeoutMs: Long) =
        session.pairRequest(pairingId, method, path, body, timeoutMs)
    override fun pairClose(pairingId: String) = session.pairClose(pairingId)
    override fun startDeviceLogin(noiseKeyB64: String, loginUrl: String, provider: String, deviceName: String, timeoutMs: Long) =
        session.startDeviceLogin(noiseKeyB64, loginUrl, provider, deviceName, timeoutMs)
    override fun pollDeviceToken(noiseKeyB64: String, loginUrl: String, deviceCode: String, timeoutMs: Long) =
        session.pollDeviceToken(noiseKeyB64, loginUrl, deviceCode, timeoutMs)
    override fun requestAccountPhoneAdmit(dial: PenPairingDialRequest, assertionJson: String, deviceName: String, platform: String) =
        session.requestAccountPhoneAdmit(dial, assertionJson, deviceName, platform)
    override fun fetchAccountRoomKey(dial: PenPairingDialRequest) = session.fetchAccountRoomKey(dial)
    override fun pairReadFirstFrame(dial: PenPairingDialRequest, wsPath: String, timeoutMs: Long) =
        session.pairReadFirstFrame(dial, wsPath, timeoutMs)
    override fun registerPushDevice(noiseKeyB64: String, baseUrl: String, accountId: String, deviceId: String, platform: String, pushToken: String, environment: String, entitlement: String, timeoutMs: Long) =
        session.registerPushDevice(noiseKeyB64, baseUrl, accountId, deviceId, platform, pushToken, environment, entitlement, timeoutMs)
    override fun unregisterPushDevice(noiseKeyB64: String, baseUrl: String, accountId: String, deviceId: String, entitlement: String, timeoutMs: Long) =
        session.unregisterPushDevice(noiseKeyB64, baseUrl, accountId, deviceId, entitlement, timeoutMs)
    override fun enqueueOutboxMessage(entryId: String, clientRequestId: String, environmentId: String, threadId: String, payloadJson: String, nowMs: Long, kind: NativeOutboxKind) =
        session.enqueueOutboxMessage(entryId, clientRequestId, environmentId, threadId, payloadJson, nowMs, kind)
    override fun takeReadyOutboxEntries(environmentId: String, socketGeneration: Long, nowMs: Long, maxEntries: Int) =
        session.takeReadyOutboxEntries(environmentId, socketGeneration, nowMs, maxEntries)
    override fun onOutboxSocketReconnected(environmentId: String, newSocketGeneration: Long, nowMs: Long) =
        session.onOutboxSocketReconnected(environmentId, newSocketGeneration, nowMs)
    override fun ackOutboxDelivered(clientRequestId: String, nowMs: Long) = session.ackOutboxDelivered(clientRequestId, nowMs)
    override fun recordOutboxFailure(clientRequestId: String, socketGeneration: Long, error: String, permanent: Boolean, nowMs: Long) =
        session.recordOutboxFailure(clientRequestId, socketGeneration, error, permanent, nowMs)
    override fun retryOutboxEntry(entryId: String, nowMs: Long) = session.retryOutboxEntry(entryId, nowMs)
    override fun nextOutboxRetryDeadlineMs(environmentId: String): Long? = session.nextOutboxRetryDeadlineMs(environmentId)
    override fun cancelOutboxEntry(entryId: String, nowMs: Long) = session.cancelOutboxEntry(entryId, nowMs)
    override fun listOutboxEntries(environmentId: String?) = session.listOutboxEntries(environmentId)

    override fun queryShellCards(environmentId: String?, limit: Int): List<NativeShellCardRecord> {
        val v3Cards = session.queryRootCardsPage(
            RustRootCardsPageQuery(environmentId = environmentId, rootOnly = false, archived = false, limit = limit),
        )?.cards
        return if (!v3Cards.isNullOrEmpty()) v3Cards.map(LiveGoatCoreClientProjections::shellCardV3ToRecord)
        else session.queryShellCards(environmentId, limit)
    }

    override fun listActivityItems(nowMs: Long): List<NativeActivityItemRecord> = session.listActivityItems(nowMs)
    override fun clearVolatileCache() = session.clearVolatileCache()
    override fun willResignActive(nowMs: Long): NativeLifecycleReport = session.willResignActive(nowMs)
    override fun quiesceAndClose(deadlineMs: Long, nowMs: Long): NativeQuiesceReport =
        if (deadlineMs <= 0L) session.backgroundTimeExpiring(nowMs) else session.quiesceAndClose(deadlineMs, nowMs)
    internal fun didEnterBackground(nowMs: Long): NativeQuiesceReport = session.didEnterBackground(nowMs)
    internal fun backgroundTimeExpiring(nowMs: Long): NativeQuiesceReport = session.backgroundTimeExpiring(nowMs)
    override fun resumeWrites(nowMs: Long): NativeLifecycleReport = session.resumeWrites(nowMs)
    override fun trimMemory(keepActiveSurface: Boolean): NativeTrimReport = session.trimMemory(keepActiveSurface)
    override fun shutdown(nowMs: Long): NativeQuiesceReport = session.shutdown(nowMs).also {
        socketCallbackExecutors.clear()
        synchronized(zstdOfferLock) { offeredZstdSockets.clear() }
        callbackPool.shutdown()
    }
    override fun ffiMetrics(): FfiBoundaryMetricsSnapshot = session.ffiMetrics()
    override fun canonicalHostWsMethod(method: String): String = DirectCoreUtilityUniFfi.canonicalHostWsMethod(method) ?: method

    companion object {
        internal const val PKG: String = "expo.modules.goatpenrs.core"
        internal const val DIRECT_HINTS_FILENAME: String = "pen-direct-hints.json"
        internal const val MIN_PEN_SOCKET_CAP: Int = 64

        internal fun defaultDirectHintsPath(conversationsDbPath: String, shellStorePath: String? = null, cacheDir: File? = null): String =
            UniFFINativeClientConfig.defaultDirectHintsPath(conversationsDbPath, shellStorePath, cacheDir)
        internal fun createForTest(session: NativeClientFfiSession, directHintsPath: String? = null): UniFFINativeClientBridge =
            UniFFINativeClientBridge(session, directHintsPath)
        fun isAvailable(): Boolean = UniFFINativeClientConfig.isAvailable()
        fun availabilityDiagnostic(): String = UniFFINativeClientConfig.availabilityDiagnostic()
        fun open(
            conversationsDbPath: String,
            shellStorePath: String? = null,
            penChannel: PenChannel = PenChannel.RELEASE,
            directHintsPath: String? = defaultDirectHintsPath(conversationsDbPath, shellStorePath),
        ): UniFFINativeClientBridge = UniFFINativeClientBridge(
            UniFFINativeClientConfig.openSession(conversationsDbPath, shellStorePath, penChannel, directHintsPath),
            directHintsPath,
        )
    }
}
