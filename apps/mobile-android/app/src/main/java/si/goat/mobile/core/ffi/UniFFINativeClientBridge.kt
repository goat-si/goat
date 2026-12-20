package si.goat.mobile.core.ffi

import android.os.Build
import si.goat.mobile.core.ffi.UniFFINativeClientParsers.buildFfiClientSurface
import si.goat.mobile.core.ffi.UniFFINativeClientParsers.extractMarkdownText
import si.goat.mobile.core.ffi.UniFFINativeClientParsers.parseActivityItem
import si.goat.mobile.core.ffi.UniFFINativeClientParsers.parseClientChange
import si.goat.mobile.core.ffi.UniFFINativeClientParsers.parseLifecycleReport
import si.goat.mobile.core.ffi.UniFFINativeClientParsers.parseOutboxEntry
import si.goat.mobile.core.ffi.UniFFINativeClientParsers.parseOutboundFrame
import si.goat.mobile.core.ffi.UniFFINativeClientParsers.parseQuiesceReport
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.constructRecord
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.enumConstant
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.hasProperty
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.hasWritableProperty
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.invokeInstance
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.invokeStatic
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.loadClassOrNull
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.readBoolean
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.readInt
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.readLong
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.readNullableString
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.readProperty
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.readString
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.requireClass
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.writeProperty
import si.goat.mobile.core.storage.SQLiteCatalogMetadataProvider
import java.io.File
import java.lang.reflect.Proxy
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.Executor
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors
import java.util.concurrent.RejectedExecutionException
import java.util.concurrent.ThreadFactory
import java.util.concurrent.atomic.AtomicInteger
import si.goat.mobile.core.models.GoatCoreLog
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.threads.ThreadsShellMachineCounts

/**
 * Authoritative hot-shell card summary returned by Rust `NativeClientHandle::shell_cards_summary` (`RS-1`).
 */
data class NativeShellSummaryRecord(
    val totalCards: Long = 0L,
    val ownedCards: Long = 0L,
    val unreadTotal: Long = 0L,
    val archivedCards: Long = 0L,
    val totalRunning: Long = 0L,
    val totalNeedsYou: Long = 0L,
    val machines: Map<String, ThreadsShellMachineCounts> = emptyMap(),
)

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

    internal val conversationCache: Any by lazy { invokeInstance(handle, "conversationCache")!! }
    internal val shellCache: Any by lazy { invokeInstance(handle, "shellCache")!! }
    internal val penTransport: Any by lazy { invokeInstance(handle, "penTransport")!! }
    internal val rpc: Any by lazy { invokeInstance(handle, "rpc")!! }
    internal val composerOutbox: Any by lazy { invokeInstance(handle, "composerOutbox")!! }
    internal val notesStore: Any by lazy { invokeInstance(handle, "notes")!! }
    private val threadSessionHandle: Any by lazy { invokeInstance(handle, "threadSession")!! }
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

    private fun socketCallbackExecutor(environmentId: String): Executor =
        socketCallbackExecutors.computeIfAbsent(environmentId) {
            UniFFIPenSocketProxy.PerKeySerializingExecutor(callbackPool)
        }

    @Volatile
    private var inboundFrameListener: ((environmentId: String, socketId: String, rawJson: String) -> Unit)? = null

    @Volatile
    private var socketCloseDetailListener: ((environmentId: String, socketId: String, code: Int, reason: String, refusalReason: String?) -> Unit)? = null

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

    override fun subscribeWake(onWake: (revision: Long, pendingChanges: Long) -> Unit): Long {
        val listenerInterface = requireClass("$PKG.NativeClientWakeListener")
        val proxy = Proxy.newProxyInstance(
            listenerInterface.classLoader,
            arrayOf(listenerInterface),
        ) { proxyInstance, method, args ->
            when (method.name) {
                "equals" -> proxyInstance === args?.firstOrNull()
                "hashCode" -> System.identityHashCode(proxyInstance)
                "toString" -> "UniFFINativeClientWakeListenerProxy@${System.identityHashCode(proxyInstance)}"
                "onNativeChangesAvailable" -> {
                    if (!args.isNullOrEmpty() && args[0] != null) {
                        val signal = args[0]!!
                        val rev = readLong(signal, "revision")
                        val pending = readLong(signal, "pendingChanges")
                        try { wakeCallbackExecutor.execute { runCatching { onWake(rev, pending) } } } catch (_: RejectedExecutionException) {}
                    }
                    Unit
                }
                else -> Unit
            }
        }
        return UniFFIReflectionSupport.toLongOrNull(invokeInstance(handle, "subscribeWake", proxy)) ?: 0L
    }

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

    /**
     * Reads authoritative global and per-environment shell card counts directly from Rust
     * `NativeClientHandle::shell_cards_summary()` (`RS-1`).
     *
     * Returns `null` when `shellCardsSummary()` or any per-environment `cardsCounts()` query fails
     * (e.g. store suspended/paused/stale generation) so callers never mistake a failed read for an
     * authoritative all-zero shell store.
     */
    fun shellSummary(): NativeShellSummaryRecord? = runCatching {
        val raw = invokeInstance(handle, "shellCardsSummary") ?: return null
        val total = readLong(raw, "total")
        val owned = readLong(raw, "ownedTotal")
        val unread = readLong(raw, "unreadTotal")
        val globalStatus = aggregateStatusBuckets(readProperty(raw, "byStatus") as? List<*>)
        val envBuckets = (readProperty(raw, "byEnvironment") as? List<*>).orEmpty().filterNotNull()
        val machines = LinkedHashMap<String, ThreadsShellMachineCounts>(envBuckets.size)
        if (envBuckets.size == 1) {
            val envId = readString(envBuckets[0], "key")
            if (envId.isNotBlank()) {
                machines[envId] = toMachineCounts(envId, readLong(envBuckets[0], "count"), globalStatus)
            }
        } else if (envBuckets.size > 1) {
            val readClass = enumConstant(resolveFfiClassName(ffiPackage, "CacheReadClass"), "REQUIRED")
            val filterClass = requireClass(resolveFfiClassName(ffiPackage, "FfiShellCardCountFilter"))
            for (bucket in envBuckets) {
                val envId = readString(bucket, "key")
                if (envId.isBlank()) continue
                val generation = UniFFIReflectionSupport.toLongOrNull(
                    invokeInstance(shellCache, "generation"),
                ) ?: 0L
                val filter = constructRecord(filterClass, envId, null, false)
                val envCounts = invokeInstance(shellCache, "cardsCounts", generation, readClass, filter)
                    ?: return null
                val envStatus = aggregateStatusBuckets(readProperty(envCounts, "byStatus") as? List<*>)
                machines[envId] = toMachineCounts(envId, readLong(bucket, "count"), envStatus)
            }
        }
        NativeShellSummaryRecord(
            totalCards = total,
            ownedCards = owned,
            unreadTotal = unread,
            archivedCards = globalStatus.archived,
            totalRunning = globalStatus.running,
            totalNeedsYou = globalStatus.needsYou,
            machines = machines,
        )
    }.getOrNull()

    /**
     * Runs Rust's idempotent one-time legacy SQLite import into `shell-store.sqlite` (passing
     * `conversationsDbPath` into `FfiLegacyImportSources`, `RS-1`).
     *
     * Returns `true` once import reaches `COMPLETE` or `IMPORTED_PENDING_CLEANUP`, or `false` if
     * deferred/interrupted/failed so callers can retry on the next foreground transition.
     */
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
        val optsClass = requireClass("$PKG.PenOpenOptions")
        val ffiOpts = constructRecord(
            optsClass,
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
        val listenerInterface = loadClassOrNull("$PKG.PenSocketListener")
        if (listenerInterface != null) {
            val proxy = UniFFIPenSocketProxy.build(
                listenerInterface = listenerInterface,
                environmentId = environmentId,
                callbackExecutor = socketCallbackExecutor(environmentId),
                onAttach = { socketId, tsMs -> attachSocket(environmentId, socketId, tsMs) },
                onIngest = { socketId, epoch, text, tsMs ->
                    ingestRawFrame(environmentId, socketId, epoch, text, tsMs)
                },
                onSendRaw = { socketId, payloadJson -> sendRawTextFrame(socketId, payloadJson) },
                onClosed = { socketId, epoch, code, reason, refusalReason, tsMs ->
                    socketCloseDetailListener?.invoke(environmentId, socketId, code, reason, refusalReason)
                    onSocketClosed(environmentId, socketId, epoch, code, reason, tsMs)
                },
                onInboundFrame = { socketId, text ->
                    inboundFrameListener?.invoke(environmentId, socketId, text)
                },
            )
            GoatCoreLog.i("Opening Pen socket via PenTransportManager env=$environmentId socketId=${options.socketId} nodeId=${options.nodeId}")
            invokeInstance(penTransport, "openSocket", ffiOpts, proxy)
        } else {
            GoatCoreLog.w("PenSocketListener class missing; falling back to NativeClientHandle.openManagedSocket env=$environmentId")
            invokeInstance(handle, "openManagedSocket", environmentId, ffiOpts, nowMs)
        }
    }

    override fun attachSocket(environmentId: String, socketId: String, nowMs: Long): Long {
        val outcome = invokeInstance(handle, "attachSocket", environmentId, socketId, nowMs) ?: return 0L
        return readLong(outcome, "attachmentEpoch")
    }

    override fun onSocketClosed(
        environmentId: String,
        socketId: String,
        attachmentEpoch: Long,
        closeCode: Int?,
        reason: String,
        nowMs: Long,
    ) {
        invokeInstance(
            handle,
            "onSocketClosed",
            environmentId,
            socketId,
            attachmentEpoch,
            closeCode?.toUShort(),
            reason,
            nowMs,
        )
    }

    override fun closePenSocket(socketId: String, code: Int, reason: String) {
        runCatching {
            invokeInstance(penTransport, "closeSocket", socketId, code.toUShort(), reason)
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
        val spec = constructRecord(
            requireClass("$PKG.FfiRpcRequestSpec"),
            environmentId,
            method,
            paramsJson,
            timeoutMs?.toULong(),
        )
        val raw = invokeInstance(
            handle,
            "sendRpcRequest",
            spec,
            socketId,
            attachmentEpoch,
            clientRequestId,
            sendViaPen,
            nowMs,
        ) ?: error("NativeClientHandle.sendRpcRequest returned null")
        return parseOutboundFrame(raw)
    }

    override fun cancelRpcRequest(requestId: String): Boolean =
        runCatching {
            invokeInstance(handle, "cancelRpcRequest", requestId) as? Boolean ?: false
        }.getOrDefault(false)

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
        val ffiTopic = constructRecord(requireClass("$PKG.FfiStreamTopic"), environmentId, topic, cursor)
        val raw = invokeInstance(
            rpc,
            "subscribe",
            scopeId,
            socketId,
            attachmentEpoch,
            ffiTopic,
            paramsJson,
        ) ?: error("HostRpcClientHandle.subscribe returned null")
        val outbound = parseOutboundFrame(raw)
        if (sendViaPen) {
            invokeInstance(penTransport, "sendText", socketId, outbound.payloadJson)
        }
        return outbound
    }

    override fun unsubscribeStream(
        socketId: String,
        subscriptionId: String,
        sendViaPen: Boolean,
    ): NativeRpcOutboundFrame? {
        val raw = invokeInstance(rpc, "unsubscribe", subscriptionId) ?: return null
        val outbound = parseOutboundFrame(raw)
        if (sendViaPen) {
            val targetSocket = outbound.socketId.ifBlank { socketId }
            invokeInstance(penTransport, "sendText", targetSocket, outbound.payloadJson)
        }
        return outbound
    }

    override fun sendRawTextFrame(socketId: String, payloadJson: String) {
        invokeInstance(penTransport, "sendText", socketId, payloadJson)
    }

    override fun ingestRawFrame(
        environmentId: String,
        socketId: String,
        attachmentEpoch: Long,
        rawJson: String,
        nowMs: Long,
    ) {
        invokeInstance(handle, "ingestRawFrame", environmentId, socketId, attachmentEpoch, rawJson, nowMs)
    }

    override fun compiledRelays(): List<String> {
        val svc = penPairingService ?: return PenChannel.DEFAULT_RELEASE_RELAYS
        return (invokeInstance(svc, "compiledRelays") as? List<*>)
            ?.filterIsInstance<String>()
            ?.takeIf { it.isNotEmpty() }
            ?: PenChannel.DEFAULT_RELEASE_RELAYS
    }

    override fun newPenIdentity(): PenPhoneIdentityRecord {
        val raw = invokeStatic(topLevelClass, "penPairingNewIdentity")
            ?: error("penPairingNewIdentity returned null")
        return PenPhoneIdentityRecord(
            nodeId = readString(raw, "nodeId"),
            noisePubB64 = readString(raw, "noisePubB64"),
            signPubB64 = readString(raw, "signPubB64"),
            noiseKeyB64 = readNullableString(raw, "noiseKeyB64").orEmpty(),
        )
    }

    override fun identityFromNoiseKey(noiseKeyB64: String): PenPhoneIdentityRecord {
        val raw = invokeStatic(topLevelClass, "penPairingIdentityFromNoiseKey", noiseKeyB64)
            ?: error("penPairingIdentityFromNoiseKey returned null")
        return PenPhoneIdentityRecord(
            nodeId = readString(raw, "nodeId"),
            noisePubB64 = readString(raw, "noisePubB64"),
            signPubB64 = readString(raw, "signPubB64"),
            noiseKeyB64 = noiseKeyB64,
        )
    }

    override fun pairOpen(dial: PenPairingDialRequest, inviteSecretB64: String): PenPairingOpenedRecord {
        val svc = penPairingService ?: error("PenPairingService unavailable")
        val ffiDial = constructRecord(
            requireClass("$PKG.PenServiceDial"),
            dial.nodeId,
            dial.remoteNoisePubB64,
            dial.localNoiseKeyB64,
            dial.relays,
            dial.direct,
            dial.service,
            dial.timeoutMs,
        )
        val opened = invokeInstance(svc, "pairOpen", ffiDial, inviteSecretB64)
            ?: error("PenPairingService.pairOpen returned null")
        return PenPairingOpenedRecord(
            pairingId = readString(opened, "pairingId"),
            code = readString(opened, "code"),
            sasB64 = readString(opened, "sasB64"),
            handshakeHashB64 = readString(opened, "handshakeHashB64"),
        )
    }

    override fun pairRequest(
        pairingId: String,
        method: String,
        path: String,
        body: String,
        timeoutMs: Long,
    ): PenPairingHttpResponse {
        val svc = penPairingService ?: error("PenPairingService unavailable")
        val resp = invokeInstance(svc, "pairRequest", pairingId, method, path, body, timeoutMs)
            ?: error("PenPairingService.pairRequest returned null")
        return PenPairingHttpResponse(readInt(resp, "status"), readString(resp, "body"))
    }

    override fun pairClose(pairingId: String) {
        penPairingService?.let { svc -> runCatching { invokeInstance(svc, "pairClose", pairingId) } }
    }

    override fun startDeviceLogin(
        noiseKeyB64: String,
        loginUrl: String,
        provider: String,
        deviceName: String,
        timeoutMs: Long,
    ): String {
        val svc = penPairingService ?: error("PenPairingService unavailable")
        return invokeInstance(
            svc,
            "startDeviceLogin",
            noiseKeyB64,
            loginUrl,
            provider,
            deviceName,
            timeoutMs.toULong(),
        ) as? String ?: error("PenPairingService.startDeviceLogin returned null")
    }

    override fun pollDeviceToken(
        noiseKeyB64: String,
        loginUrl: String,
        deviceCode: String,
        timeoutMs: Long,
    ): String {
        val svc = penPairingService ?: error("PenPairingService unavailable")
        return invokeInstance(
            svc,
            "pollDeviceToken",
            noiseKeyB64,
            loginUrl,
            deviceCode,
            timeoutMs.toULong(),
        ) as? String ?: error("PenPairingService.pollDeviceToken returned null")
    }

    override fun requestAccountPhoneAdmit(
        dial: PenPairingDialRequest,
        assertionJson: String,
        deviceName: String,
        platform: String,
    ): String {
        val svc = penPairingService ?: error("PenPairingService unavailable")
        val ffiDial = constructRecord(
            requireClass("$PKG.PenServiceDial"),
            dial.nodeId,
            dial.remoteNoisePubB64,
            dial.localNoiseKeyB64,
            dial.relays,
            dial.direct,
            dial.service,
            dial.timeoutMs,
        )
        return invokeInstance(
            svc,
            "requestAccountPhoneAdmit",
            ffiDial,
            assertionJson,
            deviceName,
            platform,
        ) as? String ?: error("PenPairingService.requestAccountPhoneAdmit returned null")
    }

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
    ): Boolean {
        val svc = penPairingService ?: error("PenPairingService unavailable")
        val raw = invokeInstance(
            svc,
            "registerPushDevice",
            noiseKeyB64,
            baseUrl,
            accountId,
            deviceId,
            platform,
            pushToken,
            environment,
            entitlement,
            timeoutMs.toULong(),
        ) ?: error("PenPairingService.registerPushDevice returned null")
        return readBoolean(raw, "registered", true)
    }

    override fun unregisterPushDevice(
        noiseKeyB64: String,
        baseUrl: String,
        accountId: String,
        deviceId: String,
        entitlement: String,
        timeoutMs: Long,
    ) {
        val svc = penPairingService ?: error("PenPairingService unavailable")
        invokeInstance(
            svc,
            "unregisterPushDevice",
            noiseKeyB64,
            baseUrl,
            accountId,
            deviceId,
            entitlement,
            timeoutMs.toULong(),
        )
    }

    override fun queryShellCards(environmentId: String?, limit: Int): List<NativeShellCardRecord> =
        runCatching {
            val generation = UniFFIReflectionSupport.toLongOrNull(
                invokeInstance(shellCache, "generation"),
            ) ?: 0L
            val readClass = enumConstant(resolveFfiClassName(ffiPackage, "CacheReadClass"), "REQUIRED")
            val query = constructRecord(
                requireClass(resolveFfiClassName(ffiPackage, "FfiShellCardPageQuery")),
                environmentId,
                "thread",
                null,
                false,
                null,
                limit.toUInt(),
            )
            val page = invokeInstance(shellCache, "cardsQueryPage", generation, readClass, query)
                ?: return emptyList()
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

    override fun listActivityItems(nowMs: Long): List<NativeActivityItemRecord> =
        runCatching {
            val allTab = enumConstant("$PKG.FfiActivityTab", "ALL")
            val filter = constructRecord(
                requireClass("$PKG.FfiActivityFilter"),
                allTab,
                false,
                true,
                false,
                false,
                null,
            )
            (invokeInstance(threadSessionHandle, "listActivityItems", filter, nowMs) as? List<*>)
                ?.filterNotNull()
                ?.map(::parseActivityItem)
                ?: emptyList()
        }.getOrDefault(emptyList())

    override fun clearVolatileCache() {
        runCatching {
            val generation = UniFFIReflectionSupport.toLongOrNull(
                invokeInstance(shellCache, "generation"),
            ) ?: 0L
            val writeClass = enumConstant(resolveFfiClassName(ffiPackage, "CacheWriteClass"), "OPTIONAL")
            invokeInstance(shellCache, "kvClearVolatile", generation, writeClass)
        }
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
        val kindName = when (kind) {
            NativeOutboxKind.THREAD_MESSAGE -> "THREAD_MESSAGE"
            NativeOutboxKind.OFFLINE_APPROVAL -> "OFFLINE_APPROVAL"
        }
        val ffiKind = enumConstant("$PKG.FfiOutboxEntryKind", kindName)
        val request = constructRecord(
            requireClass("$PKG.FfiOutboxEnqueueRequest"),
            entryId,
            clientRequestId,
            environmentId,
            threadId,
            ffiKind,
            payloadJson,
            emptyList<String>(),
            null,
        )
        invokeInstance(composerOutbox, "enqueueOutboxEntry", request, nowMs)
        return true
    }

    override fun takeReadyOutboxEntries(
        environmentId: String,
        socketGeneration: Long,
        nowMs: Long,
        maxEntries: Int,
    ): List<NativeOutboxEntryRecord> =
        (invokeInstance(composerOutbox, "takeReadyForDispatch", environmentId, socketGeneration, nowMs, maxEntries) as? List<*>)
            ?.filterNotNull()
            ?.map(::parseOutboxEntry)
            ?: emptyList()

    override fun onOutboxSocketReconnected(
        environmentId: String,
        newSocketGeneration: Long,
        nowMs: Long,
    ): List<NativeOutboxEntryRecord> =
        (invokeInstance(composerOutbox, "onSocketReconnected", environmentId, newSocketGeneration, nowMs) as? List<*>)
            ?.filterNotNull()
            ?.map(::parseOutboxEntry)
            ?: emptyList()

    override fun ackOutboxDelivered(clientRequestId: String, nowMs: Long) {
        runCatching { invokeInstance(composerOutbox, "ackDelivered", clientRequestId, nowMs) }
    }

    override fun recordOutboxFailure(
        clientRequestId: String,
        socketGeneration: Long,
        error: String,
        permanent: Boolean,
        nowMs: Long,
    ) {
        val method = if (permanent) "recordPermanentFailure" else "recordTransientFailure"
        runCatching {
            invokeInstance(composerOutbox, method, clientRequestId, socketGeneration, error, nowMs)
        }
    }

    override fun retryOutboxEntry(entryId: String, nowMs: Long): Boolean =
        runCatching { invokeInstance(composerOutbox, "retryFailedOutboxEntry", entryId, nowMs) != null }
            .getOrDefault(false)

    override fun cancelOutboxEntry(entryId: String, nowMs: Long): Boolean =
        runCatching { invokeInstance(composerOutbox, "cancelOutboxEntry", entryId, nowMs) != null }
            .getOrDefault(false)

    override fun listOutboxEntries(environmentId: String?): List<NativeOutboxEntryRecord> =
        runCatching {
            (invokeInstance(composerOutbox, "listOutboxEntries", environmentId, null) as? List<*>)
                ?.filterNotNull()
                ?.map(::parseOutboxEntry)
                ?: emptyList()
        }.getOrDefault(emptyList())

    override fun willResignActive(nowMs: Long): NativeLifecycleReport =
        parseLifecycleReport(invokeInstance(handle, "willResignActive", nowMs))

    override fun quiesceAndClose(deadlineMs: Long, nowMs: Long): NativeQuiesceReport {
        val raw = if (deadlineMs <= 0L) {
            try {
                invokeInstance(handle, "backgroundTimeExpiring", nowMs)
            } catch (_: NoSuchMethodException) {
                invokeInstance(handle, "quiesceAndClose", 0L, nowMs)
            }
        } else {
            invokeInstance(handle, "quiesceAndClose", deadlineMs, nowMs)
        }
        return parseQuiesceReport(raw)
    }

    internal fun didEnterBackground(nowMs: Long): NativeQuiesceReport {
        val raw = try {
            invokeInstance(handle, "didEnterBackground", nowMs)
        } catch (_: NoSuchMethodException) {
            invokeInstance(handle, "quiesceAndClose", DEFAULT_QUIESCE_DEADLINE_MS, nowMs)
        }
        return parseQuiesceReport(raw)
    }

    internal fun backgroundTimeExpiring(nowMs: Long): NativeQuiesceReport =
        quiesceAndClose(deadlineMs = 0L, nowMs = nowMs)

    override fun resumeWrites(nowMs: Long): NativeLifecycleReport =
        parseLifecycleReport(invokeInstance(handle, "resumeWrites", nowMs))

    override fun trimMemory(keepActiveSurface: Boolean): NativeTrimReport {
        val raw = invokeInstance(handle, "trimMemory", keepActiveSurface)
            ?: return NativeTrimReport(0L, 0, 0, false)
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
        runCatching { invokeStatic(topLevelClass, "canonicalHostWsMethod", method)?.toString() }
            .getOrNull() ?: method

    private data class StatusCounts(
        val archived: Long = 0L,
        val running: Long = 0L,
        val needsYou: Long = 0L,
    )

    companion object {
        internal const val PKG: String = "expo.modules.goatpenrs.core"
        internal const val DIRECT_HINTS_FILENAME: String = "pen-direct-hints.json"
        internal const val MIN_PEN_SOCKET_CAP: Int = 64
        private const val DEFAULT_QUIESCE_DEADLINE_MS: Long = 20L
        private const val TOP_LEVEL_CLASS: String = "$PKG.Goat_client_coreKt"
        private const val HANDLE_CLASS: String = "$PKG.NativeClientHandle"
        private const val PAIRING_SERVICE_CLASS: String = "$PKG.PenPairingService"

        internal fun resolveFfiClassName(ffiPackage: String, simpleName: String): String =
            if (ffiPackage.endsWith("$")) "$ffiPackage$simpleName" else "$ffiPackage.$simpleName"

        internal fun defaultDirectHintsPath(
            conversationsDbPath: String,
            shellStorePath: String? = null,
            cacheDir: File? = null,
        ): String {
            val baseDir = cacheDir
                ?: shellStorePath?.let { File(it).parentFile }
                ?: File(conversationsDbPath).parentFile
            return if (baseDir != null) {
                File(baseDir, DIRECT_HINTS_FILENAME).absolutePath
            } else {
                DIRECT_HINTS_FILENAME
            }
        }

        internal fun createForTest(
            handle: Any,
            topLevelClass: Class<*> = handle.javaClass,
            penPairingService: Any? = null,
            directHintsPath: String? = null,
            ffiPackage: String = PKG,
        ): UniFFINativeClientBridge = UniFFINativeClientBridge(
            handle = handle,
            topLevelClass = topLevelClass,
            penPairingService = penPairingService,
            directHintsPath = directHintsPath,
            ffiPackage = ffiPackage,
        )

        private fun toMachineCounts(envId: String, total: Long, status: StatusCounts): ThreadsShellMachineCounts =
            ThreadsShellMachineCounts(
                machineId = envId,
                totalCards = total.coerceIn(0L, Int.MAX_VALUE.toLong()).toInt(),
                archivedCards = status.archived.coerceIn(0L, Int.MAX_VALUE.toLong()).toInt(),
                runningCards = status.running.coerceIn(0L, Int.MAX_VALUE.toLong()).toInt(),
                needsYouCards = status.needsYou.coerceIn(0L, Int.MAX_VALUE.toLong()).toInt(),
            )

        private fun aggregateStatusBuckets(rawBuckets: List<*>?): StatusCounts {
            if (rawBuckets.isNullOrEmpty()) return StatusCounts()
            var archived = 0L
            var running = 0L
            var needsYou = 0L
            for (bucket in rawBuckets.filterNotNull()) {
                val count = readLong(bucket, "count")
                when (readString(bucket, "key").trim().lowercase()) {
                    "archived" -> archived += count
                    "running" -> running += count
                    "needs_you", "needs_approval", "waiting" -> needsYou += count
                }
            }
            return StatusCounts(archived = archived, running = running, needsYou = needsYou)
        }

        fun isAvailable(): Boolean {
            // Host JVM Robolectric cannot load Android ELF `.so` libraries even when UniFFI
            // Kotlin bindings are on the classpath; report unavailable honestly under Robolectric.
            if (Build.FINGERPRINT.equals("robolectric", ignoreCase = true)) return false
            return loadClassOrNull(HANDLE_CLASS) != null && loadClassOrNull(TOP_LEVEL_CLASS) != null
        }

        fun availabilityDiagnostic(): String {
            if (Build.FINGERPRINT.equals("robolectric", ignoreCase = true)) {
                return "robolectric_jvm_fingerprint"
            }
            val missing = buildList {
                if (loadClassOrNull(HANDLE_CLASS) == null) add(HANDLE_CLASS)
                if (loadClassOrNull(TOP_LEVEL_CLASS) == null) add(TOP_LEVEL_CLASS)
            }
            return if (missing.isEmpty()) "available" else "missing_classes=${missing.joinToString(",")}"
        }

        fun open(
            conversationsDbPath: String,
            shellStorePath: String? = null,
            penChannel: PenChannel = PenChannel.RELEASE,
            directHintsPath: String? = defaultDirectHintsPath(conversationsDbPath, shellStorePath),
        ): UniFFINativeClientBridge {
            val topLevel = requireClass(TOP_LEVEL_CLASS)
            val baseConfig = invokeStatic(topLevel, "defaultNativeClientConfig", conversationsDbPath)
                ?: error("defaultNativeClientConfig returned null")
            val ffiPenChannel = enumConstant("$PKG.PenChannel", if (penChannel == PenChannel.DEV) "DEV" else "RELEASE")
            val config = applyConfigOverrides(
                baseConfig = baseConfig,
                shellStorePath = shellStorePath,
                ffiPenChannel = ffiPenChannel,
                directHintsPath = directHintsPath,
            )
            val handle = constructRecord(requireClass(HANDLE_CLASS), config)

            val pairingService = runCatching {
                val basePairCfg = invokeStatic(topLevel, "defaultPenPairingConfig")!!
                val pairCfg = applyPairingConfigOverrides(basePairCfg, ffiPenChannel)
                constructRecord(requireClass(PAIRING_SERVICE_CLASS), pairCfg)
            }.getOrNull()

            runCatching {
                invokeInstance(handle, "composerOutbox")?.let {
                    invokeInstance(it, "setMigrationCleanupComplete", true)
                }
            }
            return UniFFINativeClientBridge(handle, topLevel, pairingService, directHintsPath)
        }

        internal fun applyPairingConfigOverrides(
            basePairCfg: Any,
            ffiPenChannel: Any,
        ): Any {
            if (writeProperty(basePairCfg, "channel", ffiPenChannel)) {
                return basePairCfg
            }
            return constructRecord(
                basePairCfg.javaClass,
                ffiPenChannel,
                readProperty(basePairCfg, "pqMode"),
                readBoolean(basePairCfg, "enforceRelayAllowlist", true),
                readBoolean(basePairCfg, "allowLoopback", false),
            )
        }

        internal fun applyConfigOverrides(
            baseConfig: Any,
            shellStorePath: String?,
            ffiPenChannel: Any,
            directHintsPath: String? = null,
        ): Any {
            val penTransport = readProperty(baseConfig, "penTransport")!!
            // Inherit Rust's RS-3 default socket cap (64+) directly; never impose a lower cap (<64).
            val currentMaxActive = readInt(penTransport, "maxActiveSockets", MIN_PEN_SOCKET_CAP)
            val currentMaxPending = readInt(penTransport, "maxPendingOpens", MIN_PEN_SOCKET_CAP)
            val maxActive = maxOf(currentMaxActive, MIN_PEN_SOCKET_CAP)
            val maxPending = maxOf(currentMaxPending, MIN_PEN_SOCKET_CAP)
            val hasPenDirectHints = hasProperty(penTransport, "directHintsPath")
            val hasConfigDirectHints = hasProperty(baseConfig, "directHintsPath")

            // Mutate UniFFI-generated Kotlin `var` setters directly on the Rust-defaulted records
            // so Rust's defaults (including RS-3's 64-socket cap and future fields) are preserved
            // without positional constructor coupling.
            val canMutateInPlace = hasWritableProperty(penTransport, "channel") &&
                (currentMaxActive >= MIN_PEN_SOCKET_CAP || hasWritableProperty(penTransport, "maxActiveSockets")) &&
                (currentMaxPending >= MIN_PEN_SOCKET_CAP || hasWritableProperty(penTransport, "maxPendingOpens")) &&
                (shellStorePath == null || hasWritableProperty(baseConfig, "shellStorePath")) &&
                (directHintsPath == null || !hasPenDirectHints || hasWritableProperty(penTransport, "directHintsPath")) &&
                (directHintsPath == null || !hasConfigDirectHints || hasWritableProperty(baseConfig, "directHintsPath"))
            if (canMutateInPlace) {
                writeProperty(penTransport, "channel", ffiPenChannel)
                if (currentMaxActive < MIN_PEN_SOCKET_CAP) {
                    writeProperty(penTransport, "maxActiveSockets", maxActive)
                }
                if (currentMaxPending < MIN_PEN_SOCKET_CAP) {
                    writeProperty(penTransport, "maxPendingOpens", maxPending)
                }
                if (directHintsPath != null) {
                    if (hasPenDirectHints) {
                        writeProperty(penTransport, "directHintsPath", directHintsPath)
                    }
                    if (hasConfigDirectHints) {
                        writeProperty(baseConfig, "directHintsPath", directHintsPath)
                    }
                }
                if (shellStorePath != null) {
                    writeProperty(baseConfig, "shellStorePath", shellStorePath)
                }
                writeProperty(baseConfig, "penTransport", penTransport)
                return baseConfig
            }

            val penArgs = mutableListOf<Any?>(
                ffiPenChannel,
                readProperty(penTransport, "pqMode"),
                readBoolean(penTransport, "enforceSocketCap", true),
                maxActive,
                maxPending,
                readBoolean(penTransport, "allowLoopbackDirect", false),
                readBoolean(penTransport, "enforceRelayAllowlist", true),
            )
            if (hasPenDirectHints) penArgs += (directHintsPath ?: readNullableString(penTransport, "directHintsPath"))
            val updatedPenTransport = constructRecord(penTransport.javaClass, *penArgs.toTypedArray())

            val cfgArgs = mutableListOf<Any?>(
                readString(baseConfig, "conversationsDbPath"),
                shellStorePath ?: readNullableString(baseConfig, "shellStorePath"),
                readProperty(baseConfig, "engine"),
                readProperty(baseConfig, "conversationCache"),
                readProperty(baseConfig, "shellCache"),
                updatedPenTransport,
            )
            if (hasConfigDirectHints) cfgArgs += (directHintsPath ?: readNullableString(baseConfig, "directHintsPath"))
            return constructRecord(baseConfig.javaClass, *cfgArgs.toTypedArray())
        }
    }
}
