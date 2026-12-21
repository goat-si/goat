package si.goat.mobile.core.ffi

import si.goat.mobile.core.ffi.UniFFINativeClientParsers.buildFfiClientSurface
import si.goat.mobile.core.ffi.UniFFINativeClientParsers.extractMarkdownText
import si.goat.mobile.core.ffi.UniFFINativeClientParsers.parseActivityItem
import si.goat.mobile.core.ffi.UniFFINativeClientParsers.parseClientChange
import si.goat.mobile.core.ffi.UniFFINativeClientParsers.parseLifecycleReport
import si.goat.mobile.core.ffi.UniFFINativeClientParsers.parseOutboundFrame
import si.goat.mobile.core.ffi.UniFFINativeClientParsers.parseQuiesceReport
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.constructRecord
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.enumConstant
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.invokeInstance
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.invokeStatic
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.readBoolean
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.readInt
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.readLong
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.readProperty
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.readString
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.requireClass
import si.goat.mobile.core.models.GoatCoreLog
import si.goat.mobile.core.storage.SQLiteCatalogMetadataProvider
import si.goat.mobile.core.transport.PenChannel
import java.io.File
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.Executor
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors
import java.util.concurrent.ThreadFactory
import java.util.concurrent.atomic.AtomicInteger

/**
 * Live `M1-INT` UniFFI implementation of [NativeClientBridge] binding directly to the Rust
 * Megazord `NativeClientHandle` + `PenPairingService` generated under `expo.modules.goatpenrs.core`.
 */
class UniFFINativeClientBridge private constructor(
    private val handle: Any,
    private val topLevelClass: Class<*>,
    private val penPairingService: Any?,
    internal val directHintsPath: String? = null,
    private val ffiPackage: String = PKG,
) : NativeClientBridge {

    internal val rawHandle: Any get() = handle
    internal val conversationCache: Any by lazy { invokeInstance(handle, "conversationCache")!! }
    internal val shellCache: Any by lazy { invokeInstance(handle, "shellCache")!! }
    internal val penTransport: Any by lazy { invokeInstance(handle, "penTransport")!! }
    internal val rpc: Any by lazy { invokeInstance(handle, "rpc")!! }
    internal val composerOutbox: Any by lazy { invokeInstance(handle, "composerOutbox")!! }
    internal val notesStore: Any by lazy { invokeInstance(handle, "notes")!! }
    private val threadSessionHandle: Any by lazy { invokeInstance(handle, "threadSession")!! }

    private val pairingAndOutbox = UniFFIPairingAndOutboxAdapter(
        topLevelClass = topLevelClass,
        penPairingService = penPairingService,
        composerOutboxProvider = { composerOutbox },
    )

    private val callbackPool: ExecutorService = Executors.newFixedThreadPool(
        Runtime.getRuntime().availableProcessors().coerceIn(4, 8),
        object : ThreadFactory {
            private val threadNum = AtomicInteger(1)
            override fun newThread(task: Runnable): Thread =
                Thread(task, "goat-pen-callback-${threadNum.getAndIncrement()}").apply { isDaemon = true }
        },
    )
    private val wakeCallbackExecutor: Executor = UniFFIPenSocketProxy.PerKeySerializingExecutor(callbackPool)
    private val socketCallbackExecutors = ConcurrentHashMap<String, UniFFIPenSocketProxy.PerKeySerializingExecutor>()
    private val attachmentEpochsBySocket = ConcurrentHashMap<Pair<String, String>, Long>()
    private val zstdOfferLock = Any()
    private val offeredZstdSockets = HashSet<String>()

    internal fun recordAttachmentEpoch(environmentId: String, socketId: String, epoch: Long) {
        if (environmentId.isBlank() || socketId.isBlank() || epoch <= 0L) return
        attachmentEpochsBySocket.merge(environmentId to socketId, epoch, ::maxOf)
    }

    override fun recordedAttachmentEpoch(environmentId: String, socketId: String): Long? {
        if (environmentId.isBlank() || socketId.isBlank()) return null
        return attachmentEpochsBySocket[environmentId to socketId]
    }

    private fun resolveEffectiveEpoch(environmentId: String, socketId: String, incomingEpoch: Long): Long {
        val recorded = recordedAttachmentEpoch(environmentId, socketId) ?: 0L
        return maxOf(incomingEpoch, recorded)
    }

    private fun socketCallbackExecutor(environmentId: String): Executor =
        socketCallbackExecutors.computeIfAbsent(environmentId) {
            UniFFIPenSocketProxy.PerKeySerializingExecutor(callbackPool)
        }

    @Volatile
    private var inboundFrameListener: ((environmentId: String, socketId: String, rawJson: String) -> Unit)? = null

    @Volatile
    private var socketCloseDetailListener: ((environmentId: String, socketId: String, code: Int, reason: String, refusalReason: String?) -> Unit)? = null

    @Volatile
    private var socketOpenPathListener: ((environmentId: String, socketId: String, path: String) -> Unit)? = null

    override fun setInboundFrameListener(
        listener: ((environmentId: String, socketId: String, rawJson: String) -> Unit)?,
    ) {
        inboundFrameListener = listener
    }

    override fun setSocketCloseDetailListener(
        listener: ((environmentId: String, socketId: String, code: Int, reason: String, refusalReason: String?) -> Unit)?,
    ) {
        socketCloseDetailListener = listener
    }

    override fun setSocketOpenPathListener(
        listener: ((environmentId: String, socketId: String, path: String) -> Unit)?,
    ) {
        socketOpenPathListener = listener
    }

    override fun subscribeWake(onWake: (revision: Long, pendingChanges: Long) -> Unit): Long =
        DirectNativeClientListenersUniFfi.subscribeWake(handle, wakeCallbackExecutor, onWake) ?: 0L

    override fun unsubscribeWake(subscriptionId: Long): Boolean =
        invokeInstance(handle, "unsubscribeWake", subscriptionId) as? Boolean ?: false

    override fun drainChanges(byteBudget: Long): NativeChangeBatch {
        val raw = invokeInstance(handle, "drainChanges", byteBudget)
            ?: return NativeChangeBatch(0L, emptyList(), false, 0L)
        val rawChanges = readProperty(raw, "changes") as? List<*> ?: emptyList<Any>()
        return NativeChangeBatch(
            revision = readLong(raw, "revision"),
            changes = rawChanges.filterNotNull().map(::parseClientChange),
            hasMore = readBoolean(raw, "hasMore"),
            approxBytes = readLong(raw, "approxBytes"),
        )
    }

    override fun setActiveSurface(surface: NativeClientSurface, nowMs: Long) {
        invokeInstance(handle, "setActiveSurface", buildFfiClientSurface(surface), nowMs)
    }

    override fun activeMarkdownText(): String? =
        extractMarkdownText(invokeInstance(handle, "activeMarkdownSnapshot"))

    internal fun activeMarkdownSnapshotForThread(environmentId: String, threadId: String): String? {
        val raw = try {
            invokeInstance(handle, "activeMarkdownSnapshotForThread", environmentId, threadId)
        } catch (_: NoSuchMethodException) {
            invokeInstance(handle, "activeMarkdownSnapshot")
        }
        return extractMarkdownText(raw)
    }

    fun shellSummary(): NativeShellSummaryRecord? =
        UniFFINativeClientConfig.buildShellSummary(handle, { shellCache }, ffiPackage)

    fun runLegacyShellImportIfNeeded(
        sources: SQLiteCatalogMetadataProvider.LegacyImportDescriptor,
        nowMs: Long = System.currentTimeMillis(),
        ffiPackage: String = this.ffiPackage,
    ): Boolean = try {
        SQLiteCatalogMetadataProvider.runLegacyImportOnShellCache(
            shellCacheHandle = shellCache,
            descriptor = sources,
            nowMs = nowMs,
            ffiPackage = ffiPackage,
        )
    } catch (err: Throwable) {
        GoatCoreLog.w("Legacy shell import deferred/failed: ${err.message ?: err::class.java.simpleName}")
        false
    }

    override fun openManagedSocket(environmentId: String, options: PenOpenSocketRequest, nowMs: Long) {
        val isSpeechRoute = options.wsPath.trim().startsWith("/ws/speech")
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
            onOpenPath = { socketId, path -> socketOpenPathListener?.invoke(environmentId, socketId, path) },
            onOfferZstd = if (isSpeechRoute) {
                null
            } else {
                { socketId -> offerClientWsZstd(socketId, "transport-$socketId", includeSchemaBinary = false) }
            },
        )
        if (DirectNativeClientListenersUniFfi.openPenSocket(penTransport, options, dispatcher)) {
            GoatCoreLog.i("Opening Pen socket via direct PenTransportManager env=$environmentId socketId=${options.socketId} nodeId=${options.nodeId}")
            return
        }
        val ffiOpts = constructRecord(
            requireClass("$PKG.PenOpenOptions"),
            options.socketId,
            options.generation,
            options.nodeId,
            options.remoteNoisePubB64,
            options.localNoiseKeyB64,
            options.localSignKeyB64,
            options.relays,
            options.fallbackRelays,
            options.direct,
            options.service,
            options.wsPath,
            options.timeoutMs,
        )
        GoatCoreLog.w("Direct PenSocketListener adapter unavailable; falling back to NativeClientHandle.openManagedSocket env=$environmentId")
        invokeInstance(handle, "openManagedSocket", environmentId, ffiOpts, nowMs)
    }

    override fun attachSocket(environmentId: String, socketId: String, nowMs: Long): Long {
        val outcome = invokeInstance(handle, "attachSocket", environmentId, socketId, nowMs) ?: return 0L
        val epoch = readLong(outcome, "attachmentEpoch")
        recordAttachmentEpoch(environmentId, socketId, epoch)
        return epoch
    }

    override fun onSocketClosed(
        environmentId: String,
        socketId: String,
        attachmentEpoch: Long,
        closeCode: Int?,
        reason: String,
        nowMs: Long,
    ) {
        val effectiveEpoch = resolveEffectiveEpoch(environmentId, socketId, attachmentEpoch)
        try {
            invokeInstance(handle, "onSocketClosed", environmentId, socketId, effectiveEpoch, closeCode?.toUShort(), reason, nowMs)
        } finally {
            attachmentEpochsBySocket.remove(environmentId to socketId)
            synchronized(zstdOfferLock) { offeredZstdSockets.remove(socketId) }
        }
    }

    override fun closePenSocket(socketId: String, code: Int, reason: String) {
        synchronized(zstdOfferLock) { offeredZstdSockets.remove(socketId) }
        runCatching { invokeInstance(penTransport, "closeSocket", socketId, code.toUShort(), reason) }
    }

    override fun offerClientWsZstd(
        socketId: String,
        reqId: String,
        includeSchemaBinary: Boolean,
    ): Boolean {
        if (socketId.isBlank() || reqId.isBlank()) return false
        synchronized(zstdOfferLock) {
            if (socketId in offeredZstdSockets) return true
            val offered = runCatching {
                DirectNativeClientListenersUniFfi.offerClientWsZstd(
                    penTransport = penTransport,
                    socketId = socketId,
                    reqId = reqId,
                    includeSchemaBinary = includeSchemaBinary,
                )
            }.onFailure { err ->
                GoatCoreLog.w("client_ws.zstd/1 offer unavailable socketId=$socketId: ${err.message}")
            }.getOrDefault(false)
            if (offered) offeredZstdSockets.add(socketId)
            return offered
        }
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
        val spec = constructRecord(requireClass("$PKG.FfiRpcRequestSpec"), environmentId, method, paramsJson, timeoutMs?.toULong())
        val effectiveEpoch = resolveEffectiveEpoch(environmentId, socketId, attachmentEpoch)
        val raw = invokeInstance(handle, "sendRpcRequest", spec, socketId, effectiveEpoch, clientRequestId, sendViaPen, nowMs)
            ?: error("NativeClientHandle.sendRpcRequest returned null")
        return parseOutboundFrame(raw)
    }

    override fun cancelRpcRequest(requestId: String): Boolean =
        runCatching { invokeInstance(handle, "cancelRpcRequest", requestId) as? Boolean ?: false }.getOrDefault(false)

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
        val compactScopeId = RpcScopeIdCompactor.compact(scopeId)
        val effectiveEpoch = resolveEffectiveEpoch(environmentId, socketId, attachmentEpoch)
        val ffiTopic = constructRecord(requireClass("$PKG.FfiStreamTopic"), environmentId, topic, cursor)
        val raw = invokeInstance(rpc, "subscribe", compactScopeId, socketId, effectiveEpoch, ffiTopic, paramsJson)
            ?: error("HostRpcClientHandle.subscribe returned null")
        val outbound = parseOutboundFrame(raw)
        if (sendViaPen) invokeInstance(penTransport, "sendText", socketId, outbound.payloadJson)
        return outbound
    }

    override fun unsubscribeStream(socketId: String, subscriptionId: String, sendViaPen: Boolean): NativeRpcOutboundFrame? {
        val raw = invokeInstance(rpc, "unsubscribe", subscriptionId) ?: return null
        val outbound = parseOutboundFrame(raw)
        if (sendViaPen) invokeInstance(penTransport, "sendText", outbound.socketId.ifBlank { socketId }, outbound.payloadJson)
        return outbound
    }

    override fun sendRawTextFrame(socketId: String, payloadJson: String) {
        invokeInstance(penTransport, "sendText", socketId, payloadJson)
    }

    override fun ingestRawFrame(environmentId: String, socketId: String, attachmentEpoch: Long, rawJson: String, nowMs: Long) {
        val effectiveEpoch = resolveEffectiveEpoch(environmentId, socketId, attachmentEpoch)
        invokeInstance(handle, "ingestRawFrame", environmentId, socketId, effectiveEpoch, rawJson, nowMs)
    }

    // ---- Pairing, Auth, Push & Outbox Delegates ----

    override fun compiledRelays() = pairingAndOutbox.compiledRelays()
    override fun newPenIdentity() = pairingAndOutbox.newPenIdentity()
    override fun identityFromNoiseKey(noiseKeyB64: String) = pairingAndOutbox.identityFromNoiseKey(noiseKeyB64)
    override fun pairOpen(dial: PenPairingDialRequest, inviteSecretB64: String) = pairingAndOutbox.pairOpen(dial, inviteSecretB64)
    override fun pairRequest(pairingId: String, method: String, path: String, body: String, timeoutMs: Long) =
        pairingAndOutbox.pairRequest(pairingId, method, path, body, timeoutMs)
    override fun pairClose(pairingId: String) = pairingAndOutbox.pairClose(pairingId)
    override fun startDeviceLogin(noiseKeyB64: String, loginUrl: String, provider: String, deviceName: String, timeoutMs: Long) =
        pairingAndOutbox.startDeviceLogin(noiseKeyB64, loginUrl, provider, deviceName, timeoutMs)
    override fun pollDeviceToken(noiseKeyB64: String, loginUrl: String, deviceCode: String, timeoutMs: Long) =
        pairingAndOutbox.pollDeviceToken(noiseKeyB64, loginUrl, deviceCode, timeoutMs)
    override fun requestAccountPhoneAdmit(dial: PenPairingDialRequest, assertionJson: String, deviceName: String, platform: String) =
        pairingAndOutbox.requestAccountPhoneAdmit(dial, assertionJson, deviceName, platform)
    override fun registerPushDevice(noiseKeyB64: String, baseUrl: String, accountId: String, deviceId: String, platform: String, pushToken: String, environment: String, entitlement: String, timeoutMs: Long) =
        pairingAndOutbox.registerPushDevice(noiseKeyB64, baseUrl, accountId, deviceId, platform, pushToken, environment, entitlement, timeoutMs)
    override fun unregisterPushDevice(noiseKeyB64: String, baseUrl: String, accountId: String, deviceId: String, entitlement: String, timeoutMs: Long) =
        pairingAndOutbox.unregisterPushDevice(noiseKeyB64, baseUrl, accountId, deviceId, entitlement, timeoutMs)
    override fun enqueueOutboxMessage(entryId: String, clientRequestId: String, environmentId: String, threadId: String, payloadJson: String, nowMs: Long, kind: NativeOutboxKind) =
        pairingAndOutbox.enqueueOutboxMessage(entryId, clientRequestId, environmentId, threadId, payloadJson, nowMs, kind)
    override fun takeReadyOutboxEntries(environmentId: String, socketGeneration: Long, nowMs: Long, maxEntries: Int) =
        pairingAndOutbox.takeReadyOutboxEntries(environmentId, socketGeneration, nowMs, maxEntries)
    override fun onOutboxSocketReconnected(environmentId: String, newSocketGeneration: Long, nowMs: Long) =
        pairingAndOutbox.onOutboxSocketReconnected(environmentId, newSocketGeneration, nowMs)
    override fun ackOutboxDelivered(clientRequestId: String, nowMs: Long) = pairingAndOutbox.ackOutboxDelivered(clientRequestId, nowMs)
    override fun recordOutboxFailure(clientRequestId: String, socketGeneration: Long, error: String, permanent: Boolean, nowMs: Long) =
        pairingAndOutbox.recordOutboxFailure(clientRequestId, socketGeneration, error, permanent, nowMs)
    override fun retryOutboxEntry(entryId: String, nowMs: Long) = pairingAndOutbox.retryOutboxEntry(entryId, nowMs)
    override fun cancelOutboxEntry(entryId: String, nowMs: Long) = pairingAndOutbox.cancelOutboxEntry(entryId, nowMs)
    override fun listOutboxEntries(environmentId: String?) = pairingAndOutbox.listOutboxEntries(environmentId)

    // ---- Cache, Activity, Lifecycle & Metrics ----

    override fun queryShellCards(environmentId: String?, limit: Int): List<NativeShellCardRecord> = runCatching {
        val generation = UniFFIReflectionSupport.toLongOrNull(invokeInstance(shellCache, "generation")) ?: 0L
        val readClass = enumConstant(resolveFfiClassName(ffiPackage, "CacheReadClass"), "REQUIRED")
        val query = constructRecord(
            requireClass(resolveFfiClassName(ffiPackage, "FfiShellCardPageQuery")),
            environmentId, "thread", null, false, null, limit.toUInt(),
        )
        val page = invokeInstance(shellCache, "cardsQueryPage", generation, readClass, query) ?: return emptyList()
        val items = readProperty(page, "items") as? List<*> ?: return emptyList()
        items.filterNotNull().map { card ->
            NativeShellCardRecord(
                environmentId = readString(card, "environmentId"),
                threadId = readString(card, "threadId"),
                title = readString(card, "title"),
                subtitle = readString(card, "subtitle"),
                projectId = readString(card, "projectId", "default"),
                status = readString(card, "status", "ready"),
                owned = readBoolean(card, "owned", true),
                unreadCount = readInt(card, "unreadCount"),
                sortTsMs = readLong(card, "sortTsMs"),
            )
        }
    }.getOrDefault(emptyList())

    override fun listActivityItems(nowMs: Long): List<NativeActivityItemRecord> = runCatching {
        val allTab = enumConstant("$PKG.FfiActivityTab", "ALL")
        val filter = constructRecord(requireClass("$PKG.FfiActivityFilter"), allTab, false, true, false, false, null)
        (invokeInstance(threadSessionHandle, "listActivityItems", filter, nowMs) as? List<*>)
            ?.filterNotNull()?.map(::parseActivityItem) ?: emptyList()
    }.getOrDefault(emptyList())

    override fun clearVolatileCache() {
        runCatching {
            val generation = UniFFIReflectionSupport.toLongOrNull(invokeInstance(shellCache, "generation")) ?: 0L
            val writeClass = enumConstant(resolveFfiClassName(ffiPackage, "CacheWriteClass"), "OPTIONAL")
            invokeInstance(shellCache, "kvClearVolatile", generation, writeClass)
        }
    }

    override fun willResignActive(nowMs: Long): NativeLifecycleReport =
        parseLifecycleReport(invokeInstance(handle, "willResignActive", nowMs))

    override fun quiesceAndClose(deadlineMs: Long, nowMs: Long): NativeQuiesceReport {
        val raw = if (deadlineMs <= 0L) {
            try { invokeInstance(handle, "backgroundTimeExpiring", nowMs) }
            catch (_: NoSuchMethodException) { invokeInstance(handle, "quiesceAndClose", 0L, nowMs) }
        } else {
            invokeInstance(handle, "quiesceAndClose", deadlineMs, nowMs)
        }
        return parseQuiesceReport(raw)
    }

    internal fun didEnterBackground(nowMs: Long): NativeQuiesceReport {
        val raw = try { invokeInstance(handle, "didEnterBackground", nowMs) }
        catch (_: NoSuchMethodException) { invokeInstance(handle, "quiesceAndClose", DEFAULT_QUIESCE_DEADLINE_MS, nowMs) }
        return parseQuiesceReport(raw)
    }

    internal fun backgroundTimeExpiring(nowMs: Long): NativeQuiesceReport = quiesceAndClose(deadlineMs = 0L, nowMs = nowMs)

    override fun resumeWrites(nowMs: Long): NativeLifecycleReport =
        parseLifecycleReport(invokeInstance(handle, "resumeWrites", nowMs))

    override fun trimMemory(keepActiveSurface: Boolean): NativeTrimReport {
        val raw = invokeInstance(handle, "trimMemory", keepActiveSurface) ?: return NativeTrimReport(0L, 0, 0, false)
        return NativeTrimReport(
            engineScopes = readLong(raw, "engineScopes"),
            evictedSessions = readInt(raw, "evictedSessions"),
            evictedMarkdownSessions = readInt(raw, "evictedMarkdownSessions"),
            conversationsTrimmed = readBoolean(raw, "conversationsTrimmed"),
        )
    }

    override fun shutdown(nowMs: Long): NativeQuiesceReport {
        runCatching { penPairingService?.let { invokeInstance(it, "shutdown") } }
        val report = parseQuiesceReport(invokeInstance(handle, "shutdown", nowMs))
        socketCallbackExecutors.clear()
        synchronized(zstdOfferLock) { offeredZstdSockets.clear() }
        callbackPool.shutdown()
        return report
    }

    override fun ffiMetrics(): FfiBoundaryMetricsSnapshot {
        val raw = invokeInstance(handle, "ffiMetrics") ?: return FfiBoundaryMetricsSnapshot()
        return FfiBoundaryMetricsSnapshot(
            rustInternalEventsTotal = readLong(raw, "rustInternalEventsTotal"),
            ffiCallsTotal = readLong(raw, "ffiCallsTotal"),
            ffiBytesOutTotal = readLong(raw, "ffiBytesOutTotal"),
            wakeSignalsTotal = readLong(raw, "wakeSignalsTotal"),
            coalescedBatchesTotal = readLong(raw, "coalescedBatchesTotal"),
            offscreenSuppressedEventsTotal = readLong(raw, "offscreenSuppressedEventsTotal"),
        )
    }

    override fun canonicalHostWsMethod(method: String): String =
        DirectCoreUtilityUniFfi.canonicalHostWsMethod(method)
            ?: runCatching { invokeStatic(topLevelClass, "canonicalHostWsMethod", method)?.toString() }.getOrNull()
            ?: method

    companion object {
        internal const val PKG: String = "expo.modules.goatpenrs.core"
        internal const val DIRECT_HINTS_FILENAME: String = "pen-direct-hints.json"
        internal const val MIN_PEN_SOCKET_CAP: Int = 64
        private const val DEFAULT_QUIESCE_DEADLINE_MS: Long = 20L

        internal fun resolveFfiClassName(ffiPackage: String, simpleName: String): String =
            UniFFINativeClientConfig.resolveFfiClassName(ffiPackage, simpleName)

        internal fun defaultDirectHintsPath(
            conversationsDbPath: String,
            shellStorePath: String? = null,
            cacheDir: File? = null,
        ): String = UniFFINativeClientConfig.defaultDirectHintsPath(conversationsDbPath, shellStorePath, cacheDir)

        internal fun createForTest(
            handle: Any,
            topLevelClass: Class<*> = handle.javaClass,
            penPairingService: Any? = null,
            directHintsPath: String? = null,
            ffiPackage: String = PKG,
        ): UniFFINativeClientBridge = UniFFINativeClientBridge(handle, topLevelClass, penPairingService, directHintsPath, ffiPackage)

        fun isAvailable(): Boolean = UniFFINativeClientConfig.isAvailable()
        fun availabilityDiagnostic(): String = UniFFINativeClientConfig.availabilityDiagnostic()

        fun open(
            conversationsDbPath: String,
            shellStorePath: String? = null,
            penChannel: PenChannel = PenChannel.RELEASE,
            directHintsPath: String? = defaultDirectHintsPath(conversationsDbPath, shellStorePath),
        ): UniFFINativeClientBridge {
            val (handle, topLevel, pairingService) = UniFFINativeClientConfig.openRawHandles(
                conversationsDbPath, shellStorePath, penChannel, directHintsPath,
            )
            return UniFFINativeClientBridge(handle, topLevel, pairingService, directHintsPath)
        }

        internal fun applyPairingConfigOverrides(basePairCfg: Any, ffiPenChannel: Any): Any =
            UniFFINativeClientConfig.applyPairingConfigOverrides(basePairCfg, ffiPenChannel)

        internal fun applyConfigOverrides(
            baseConfig: Any,
            shellStorePath: String?,
            ffiPenChannel: Any,
            directHintsPath: String? = null,
        ): Any = UniFFINativeClientConfig.applyConfigOverrides(baseConfig, shellStorePath, ffiPenChannel, directHintsPath)
    }
}
