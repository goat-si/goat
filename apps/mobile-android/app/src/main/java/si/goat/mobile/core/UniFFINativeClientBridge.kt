package si.goat.mobile.core

import android.os.Build
import si.goat.mobile.core.UniFFINativeClientParsers.buildFfiClientSurface
import si.goat.mobile.core.UniFFINativeClientParsers.extractMarkdownText
import si.goat.mobile.core.UniFFINativeClientParsers.parseActivityItem
import si.goat.mobile.core.UniFFINativeClientParsers.parseClientChange
import si.goat.mobile.core.UniFFINativeClientParsers.parseLifecycleReport
import si.goat.mobile.core.UniFFINativeClientParsers.parseOutboxEntry
import si.goat.mobile.core.UniFFINativeClientParsers.parseOutboundFrame
import si.goat.mobile.core.UniFFINativeClientParsers.parseQuiesceReport
import si.goat.mobile.core.UniFFIReflectionSupport.constructRecord
import si.goat.mobile.core.UniFFIReflectionSupport.enumConstant
import si.goat.mobile.core.UniFFIReflectionSupport.hasProperty
import si.goat.mobile.core.UniFFIReflectionSupport.hasWritableProperty
import si.goat.mobile.core.UniFFIReflectionSupport.invokeInstance
import si.goat.mobile.core.UniFFIReflectionSupport.invokeStatic
import si.goat.mobile.core.UniFFIReflectionSupport.loadClassOrNull
import si.goat.mobile.core.UniFFIReflectionSupport.readBoolean
import si.goat.mobile.core.UniFFIReflectionSupport.readInt
import si.goat.mobile.core.UniFFIReflectionSupport.readLong
import si.goat.mobile.core.UniFFIReflectionSupport.readNullableString
import si.goat.mobile.core.UniFFIReflectionSupport.readProperty
import si.goat.mobile.core.UniFFIReflectionSupport.readString
import si.goat.mobile.core.UniFFIReflectionSupport.requireClass
import si.goat.mobile.core.UniFFIReflectionSupport.writeProperty
import java.lang.reflect.Proxy
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.Executor
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors
import java.util.concurrent.RejectedExecutionException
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
) : NativeClientBridge {

    private val penTransportHandle: Any by lazy { invokeInstance(handle, "penTransport")!! }
    private val rpcHandle: Any by lazy { invokeInstance(handle, "rpc")!! }
    private val shellCacheHandle: Any by lazy { invokeInstance(handle, "shellCache")!! }
    private val threadSessionHandle: Any by lazy { invokeInstance(handle, "threadSession")!! }
    private val composerOutboxHandle: Any by lazy { invokeInstance(handle, "composerOutbox")!! }
    private val callbackPool: ExecutorService = Executors.newFixedThreadPool(
        Runtime.getRuntime().availableProcessors().coerceIn(2, 6),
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
            invokeInstance(penTransportHandle, "openSocket", ffiOpts, proxy)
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
            invokeInstance(penTransportHandle, "closeSocket", socketId, code.toUShort(), reason)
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
            rpcHandle,
            "subscribe",
            scopeId,
            socketId,
            attachmentEpoch,
            ffiTopic,
            paramsJson,
        ) ?: error("HostRpcClientHandle.subscribe returned null")
        val outbound = parseOutboundFrame(raw)
        if (sendViaPen) {
            invokeInstance(penTransportHandle, "sendText", socketId, outbound.payloadJson)
        }
        return outbound
    }

    override fun unsubscribeStream(
        socketId: String,
        subscriptionId: String,
        sendViaPen: Boolean,
    ): NativeRpcOutboundFrame? {
        val raw = invokeInstance(rpcHandle, "unsubscribe", subscriptionId) ?: return null
        val outbound = parseOutboundFrame(raw)
        if (sendViaPen) {
            val targetSocket = outbound.socketId.ifBlank { socketId }
            invokeInstance(penTransportHandle, "sendText", targetSocket, outbound.payloadJson)
        }
        return outbound
    }

    override fun sendRawTextFrame(socketId: String, payloadJson: String) {
        invokeInstance(penTransportHandle, "sendText", socketId, payloadJson)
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
                invokeInstance(shellCacheHandle, "generation"),
            ) ?: 0L
            val readClass = enumConstant("$PKG.CacheReadClass", "REQUIRED")
            val query = constructRecord(
                requireClass("$PKG.FfiShellCardPageQuery"),
                environmentId,
                "thread",
                null,
                false,
                null,
                limit.toUInt(),
            )
            val page = invokeInstance(shellCacheHandle, "cardsQueryPage", generation, readClass, query)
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
                invokeInstance(shellCacheHandle, "generation"),
            ) ?: 0L
            val writeClass = enumConstant("$PKG.CacheWriteClass", "OPTIONAL")
            invokeInstance(shellCacheHandle, "kvClearVolatile", generation, writeClass)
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
        invokeInstance(composerOutboxHandle, "enqueueOutboxEntry", request, nowMs)
        return true
    }

    override fun takeReadyOutboxEntries(
        environmentId: String,
        socketGeneration: Long,
        nowMs: Long,
        maxEntries: Int,
    ): List<NativeOutboxEntryRecord> =
        (invokeInstance(composerOutboxHandle, "takeReadyForDispatch", environmentId, socketGeneration, nowMs, maxEntries) as? List<*>)
            ?.filterNotNull()
            ?.map(::parseOutboxEntry)
            ?: emptyList()

    override fun onOutboxSocketReconnected(
        environmentId: String,
        newSocketGeneration: Long,
        nowMs: Long,
    ): List<NativeOutboxEntryRecord> =
        (invokeInstance(composerOutboxHandle, "onSocketReconnected", environmentId, newSocketGeneration, nowMs) as? List<*>)
            ?.filterNotNull()
            ?.map(::parseOutboxEntry)
            ?: emptyList()

    override fun ackOutboxDelivered(clientRequestId: String, nowMs: Long) {
        runCatching { invokeInstance(composerOutboxHandle, "ackDelivered", clientRequestId, nowMs) }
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
            invokeInstance(composerOutboxHandle, method, clientRequestId, socketGeneration, error, nowMs)
        }
    }

    override fun retryOutboxEntry(entryId: String, nowMs: Long): Boolean =
        runCatching { invokeInstance(composerOutboxHandle, "retryFailedOutboxEntry", entryId, nowMs) != null }
            .getOrDefault(false)

    override fun cancelOutboxEntry(entryId: String, nowMs: Long): Boolean =
        runCatching { invokeInstance(composerOutboxHandle, "cancelOutboxEntry", entryId, nowMs) != null }
            .getOrDefault(false)

    override fun listOutboxEntries(environmentId: String?): List<NativeOutboxEntryRecord> =
        runCatching {
            (invokeInstance(composerOutboxHandle, "listOutboxEntries", environmentId, null) as? List<*>)
                ?.filterNotNull()
                ?.map(::parseOutboxEntry)
                ?: emptyList()
        }.getOrDefault(emptyList())

    override fun willResignActive(nowMs: Long): NativeLifecycleReport =
        parseLifecycleReport(invokeInstance(handle, "willResignActive", nowMs))

    override fun quiesceAndClose(deadlineMs: Long, nowMs: Long): NativeQuiesceReport =
        parseQuiesceReport(invokeInstance(handle, "quiesceAndClose", deadlineMs, nowMs))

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

    companion object {
        internal const val PKG: String = "expo.modules.goatpenrs.core"
        private const val TOP_LEVEL_CLASS: String = "$PKG.Goat_client_coreKt"
        private const val HANDLE_CLASS: String = "$PKG.NativeClientHandle"
        private const val PAIRING_SERVICE_CLASS: String = "$PKG.PenPairingService"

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
        ): UniFFINativeClientBridge {
            val topLevel = requireClass(TOP_LEVEL_CLASS)
            val baseConfig = invokeStatic(topLevel, "defaultNativeClientConfig", conversationsDbPath)
                ?: error("defaultNativeClientConfig returned null")
            val ffiPenChannel = enumConstant("$PKG.PenChannel", if (penChannel == PenChannel.DEV) "DEV" else "RELEASE")
            val config = applyConfigOverrides(baseConfig, shellStorePath, ffiPenChannel)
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
            return UniFFINativeClientBridge(handle, topLevel, pairingService)
        }

        internal const val MIN_PEN_SOCKET_CAP: Int = 64
        internal const val MAX_PEN_CONFIG_SOCKETS: Int = 256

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
            val maxActive = maxOf(readInt(penTransport, "maxActiveSockets", MIN_PEN_SOCKET_CAP), MIN_PEN_SOCKET_CAP)
                .coerceAtMost(MAX_PEN_CONFIG_SOCKETS)
            val maxPending = maxOf(readInt(penTransport, "maxPendingOpens", MIN_PEN_SOCKET_CAP), MIN_PEN_SOCKET_CAP)
                .coerceAtMost(MAX_PEN_CONFIG_SOCKETS)

            // Prefer mutating UniFFI-generated Kotlin `var` setters directly on the Rust-defaulted
            // records so newly added Rust fields (e.g. `directHintsPath` from LANE-RS-3) are
            // preserved automatically without positional constructor coupling. Check writability
            // up-front so mixed mutable/immutable records are never partially mutated.
            val canMutateInPlace = hasWritableProperty(penTransport, "channel") &&
                hasWritableProperty(penTransport, "maxActiveSockets") &&
                hasWritableProperty(penTransport, "maxPendingOpens") &&
                (shellStorePath == null || hasWritableProperty(baseConfig, "shellStorePath"))
            if (canMutateInPlace) {
                writeProperty(penTransport, "channel", ffiPenChannel)
                writeProperty(penTransport, "maxActiveSockets", maxActive)
                writeProperty(penTransport, "maxPendingOpens", maxPending)
                if (directHintsPath != null) {
                    writeProperty(penTransport, "directHintsPath", directHintsPath)
                    if (hasWritableProperty(baseConfig, "directHintsPath")) {
                        writeProperty(baseConfig, "directHintsPath", directHintsPath)
                    }
                }
                if (shellStorePath != null) {
                    writeProperty(baseConfig, "shellStorePath", shellStorePath)
                }
                writeProperty(baseConfig, "penTransport", penTransport)
                return baseConfig
            }

            val hasDirectHints = hasProperty(penTransport, "directHintsPath")
            val resolvedDirectHints = directHintsPath ?: readNullableString(penTransport, "directHintsPath")
            val updatedPenTransport = if (hasDirectHints) {
                runCatching {
                    constructRecord(
                        penTransport.javaClass,
                        ffiPenChannel,
                        readProperty(penTransport, "pqMode"),
                        readBoolean(penTransport, "enforceSocketCap", true),
                        maxActive,
                        maxPending,
                        readBoolean(penTransport, "allowLoopbackDirect", false),
                        readBoolean(penTransport, "enforceRelayAllowlist", true),
                        resolvedDirectHints,
                    )
                }.getOrElse {
                    constructRecord(
                        penTransport.javaClass,
                        ffiPenChannel,
                        readProperty(penTransport, "pqMode"),
                        readBoolean(penTransport, "enforceSocketCap", true),
                        maxActive,
                        maxPending,
                        readBoolean(penTransport, "allowLoopbackDirect", false),
                        readBoolean(penTransport, "enforceRelayAllowlist", true),
                    )
                }
            } else {
                constructRecord(
                    penTransport.javaClass,
                    ffiPenChannel,
                    readProperty(penTransport, "pqMode"),
                    readBoolean(penTransport, "enforceSocketCap", true),
                    maxActive,
                    maxPending,
                    readBoolean(penTransport, "allowLoopbackDirect", false),
                    readBoolean(penTransport, "enforceRelayAllowlist", true),
                )
            }
            return constructRecord(
                baseConfig.javaClass,
                readString(baseConfig, "conversationsDbPath"),
                shellStorePath ?: readNullableString(baseConfig, "shellStorePath"),
                readProperty(baseConfig, "engine"),
                readProperty(baseConfig, "conversationCache"),
                readProperty(baseConfig, "shellCache"),
                updatedPenTransport,
            )
        }
    }
}
