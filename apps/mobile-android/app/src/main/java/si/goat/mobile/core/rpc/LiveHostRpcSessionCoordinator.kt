package si.goat.mobile.core.rpc

import org.json.JSONObject
import si.goat.mobile.core.ffi.RpcScopeIdCompactor
import si.goat.mobile.core.ffi.UniFFINativeClientBridge
import si.goat.mobile.core.ffi.UniFFIReflectionSupport
import si.goat.mobile.core.models.GoatCoreLog
import si.goat.mobile.core.models.HostScopedThreadId

/** Replayed or registered host stream subscription emitted by `RS-6` [LiveHostRpcSessionCoordinator]. */
internal data class ReplayedHostSubscription(
    val subscriptionId: String?,
    val scopeId: String,
    val environmentId: String,
    val topic: String,
    val paramsJson: String?,
    val cursor: String?,
    val payloadJson: String?,
    val fromRustFfi: Boolean = false,
)

/**
 * Seam over Rust `HostRpcClientHandle` (`LANE-RS-6`: `maxPendingPerEnv: 128`,
 * `replaySubscriptionsForEnvironment`, `4401` revocation fencing) so JVM unit tests can exercise
 * both Rust-bound and fallback paths without a native `.so`.
 */
internal interface RustRpcFfiAdapter {
    fun configuredMaxPendingPerEnv(): Int
    fun attachSocket(environmentId: String, socketId: String): Long
    fun clearRevocation(environmentId: String): Boolean
    fun onSocketClosed(environmentId: String, socketId: String, attachmentEpoch: Long, closeCode: Int?): Boolean
    fun subscribe(
        scopeId: String,
        environmentId: String,
        socketId: String,
        attachmentEpoch: Long,
        topic: String,
        paramsJson: String?,
        cursor: String?,
    ): ReplayedHostSubscription?
    fun unsubscribe(subscriptionId: String): String?
    fun removeScope(scopeId: String) = Unit
    fun replaySubscriptionsForEnvironment(
        environmentId: String,
        socketId: String,
        attachmentEpoch: Long,
    ): List<ReplayedHostSubscription>
}

private class UniFFIHostRpcAdapter(
    private val handle: Any,
    private val maxPendingPerEnv: Int,
) : RustRpcFfiAdapter {
    private val pkg = UniFFINativeClientBridge.PKG

    override fun configuredMaxPendingPerEnv(): Int = maxPendingPerEnv

    override fun attachSocket(environmentId: String, socketId: String): Long {
        val outcome = UniFFIReflectionSupport.invokeInstance(handle, "attachSocket", environmentId, socketId)
            ?: error("HostRpcClientHandle.attachSocket returned null")
        return UniFFIReflectionSupport.readLong(outcome, "attachmentEpoch")
    }

    override fun clearRevocation(environmentId: String): Boolean =
        UniFFIReflectionSupport.invokeInstance(handle, "clearRevocation", environmentId) as? Boolean ?: false

    override fun onSocketClosed(
        environmentId: String,
        socketId: String,
        attachmentEpoch: Long,
        closeCode: Int?,
    ): Boolean {
        val report = UniFFIReflectionSupport.invokeInstance(
            handle,
            "onSocketClosed",
            environmentId,
            socketId,
            attachmentEpoch,
            closeCode?.toUShort(),
        ) ?: return closeCode == 4401
        return UniFFIReflectionSupport.readBoolean(report, "revoked", closeCode == 4401)
    }

    override fun subscribe(
        scopeId: String,
        environmentId: String,
        socketId: String,
        attachmentEpoch: Long,
        topic: String,
        paramsJson: String?,
        cursor: String?,
    ): ReplayedHostSubscription? {
        val compactScopeId = RpcScopeIdCompactor.compact(scopeId)
        val topicClass = UniFFIReflectionSupport.loadClassOrNull("$pkg.FfiStreamTopic") ?: return null
        val ffiTopic = UniFFIReflectionSupport.constructRecord(topicClass, environmentId, topic, cursor)
        val raw = UniFFIReflectionSupport.invokeInstance(
            handle,
            "subscribe",
            compactScopeId,
            socketId,
            attachmentEpoch,
            ffiTopic,
            paramsJson,
        ) ?: return null
        return ReplayedHostSubscription(
            subscriptionId = UniFFIReflectionSupport.readNullableString(raw, "subscriptionId"),
            scopeId = scopeId,
            environmentId = environmentId,
            topic = topic,
            paramsJson = paramsJson,
            cursor = cursor,
            payloadJson = UniFFIReflectionSupport.readString(raw, "payloadJson"),
            fromRustFfi = true,
        )
    }

    override fun unsubscribe(subscriptionId: String): String? {
        val raw = UniFFIReflectionSupport.invokeInstance(handle, "unsubscribe", subscriptionId) ?: return null
        return UniFFIReflectionSupport.readNullableString(raw, "payloadJson")
    }

    override fun removeScope(scopeId: String) {
        val compactScopeId = RpcScopeIdCompactor.compact(scopeId)
        runCatching { UniFFIReflectionSupport.invokeInstance(handle, "removeScope", compactScopeId) }
    }

    override fun replaySubscriptionsForEnvironment(
        environmentId: String,
        socketId: String,
        attachmentEpoch: Long,
    ): List<ReplayedHostSubscription> {
        val list = UniFFIReflectionSupport.invokeInstance(
            handle,
            "replaySubscriptionsForEnvironment",
            environmentId,
            socketId,
            attachmentEpoch,
        ) as? List<*> ?: return emptyList()
        return list.filterNotNull().map { raw ->
            val payload = UniFFIReflectionSupport.readString(raw, "payloadJson")
            val parsed = runCatching { JSONObject(payload) }.getOrNull()
            val topic = parsed?.optString("type", "").orEmpty()
            val envId = UniFFIReflectionSupport.readString(raw, "environmentId", environmentId)
            val reconstructedScopeId = if (topic == LiveGoatCoreClient.TOPIC_SUBSCRIBE_THREAD && parsed != null) {
                val rawTid = parsed.optString("threadId", "").trim()
                val machineNode = parsed.optJSONObject("machine")?.optString("nodeId", "")?.trim().orEmpty()
                if (rawTid.isNotEmpty()) {
                    "thread:${HostScopedThreadId.format(machineNode.ifEmpty { envId }, rawTid)}"
                } else {
                    ""
                }
            } else {
                ""
            }
            ReplayedHostSubscription(
                subscriptionId = UniFFIReflectionSupport.readNullableString(raw, "subscriptionId"),
                scopeId = reconstructedScopeId,
                environmentId = envId,
                topic = topic,
                paramsJson = null,
                cursor = null,
                payloadJson = payload,
                fromRustFfi = true,
            )
        }
    }

    companion object {
        fun tryCreate(maxPendingPerEnv: Int): UniFFIHostRpcAdapter? {
            if (!UniFFINativeClientBridge.isAvailable()) return null
            val pkg = UniFFINativeClientBridge.PKG
            val topLevel = UniFFIReflectionSupport.loadClassOrNull("$pkg.Goat_client_coreKt") ?: return null
            val handleClass = UniFFIReflectionSupport.loadClassOrNull("$pkg.HostRpcClientHandle") ?: return null
            return runCatching {
                val defaults = UniFFIReflectionSupport.invokeStatic(topLevel, "defaultRpcSessionConfig")
                val handle = if (defaults != null) {
                    val configured = configureMaxPendingPerEnv(defaults, maxPendingPerEnv)
                    val companion = handleClass.getDeclaredField("Companion").get(null)
                    companion?.let { UniFFIReflectionSupport.invokeInstance(it, "withConfig", configured) }
                        ?: UniFFIReflectionSupport.constructRecord(handleClass)
                } else {
                    UniFFIReflectionSupport.constructRecord(handleClass)
                }
                UniFFIHostRpcAdapter(handle, maxPendingPerEnv)
            }.getOrNull()
        }

        private fun configureMaxPendingPerEnv(defaults: Any, maxPendingPerEnv: Int): Any {
            if (UniFFIReflectionSupport.writeProperty(defaults, "maxPendingPerEnv", maxPendingPerEnv.toUInt())) {
                return defaults
            }
            return runCatching {
                UniFFIReflectionSupport.constructRecord(
                    defaults.javaClass,
                    UniFFIReflectionSupport.readProperty(defaults, "wireProtocol"),
                    UniFFIReflectionSupport.readLong(defaults, "maxFrameBytes"),
                    UniFFIReflectionSupport.readInt(defaults, "maxPendingRequests"),
                    maxPendingPerEnv,
                    UniFFIReflectionSupport.readInt(defaults, "maxActiveSubscriptions"),
                    UniFFIReflectionSupport.readLong(defaults, "defaultTimeoutMs"),
                    UniFFIReflectionSupport.readLong(defaults, "maxTimeoutMs"),
                )
            }.getOrDefault(defaults)
        }
    }
}

/**
 * Thread-safe `RS-6` Host RPC coordinator enforcing fair per-environment pending RPC quota
 * (`maxPendingPerEnv = 128`), `4401` revocation latching, epoch-fenced socket attachment, and
 * reconnect subscription replay via Rust `HostRpcClientHandle::replay_subscriptions_for_environment`.
 */
internal class LiveHostRpcSessionCoordinator(
    val maxPendingPerEnv: Int = DEFAULT_MAX_PENDING_PER_ENV,
    ffiAdapter: RustRpcFfiAdapter? = UniFFIHostRpcAdapter.tryCreate(maxPendingPerEnv.coerceAtLeast(1)),
) {
    private data class DesiredSubscription(
        val scopeId: String,
        val environmentId: String,
        val topic: String,
        var paramsJson: String?,
        var cursor: String?,
        var ffiSubscriptionId: String? = null,
        var bridgeSubscriptionId: String? = null,
    )

    private val lock = Any()
    private val effectiveMaxPending = maxPendingPerEnv.coerceAtLeast(1)
    private val ffi: RustRpcFfiAdapter? = ffiAdapter
    private val epochByEnv = HashMap<String, Long>()
    private val socketByEnv = HashMap<String, String>()
    private val revokedEnvs = HashSet<String>()
    private val pendingQuotaByEnv = HashMap<String, MutableSet<String>>()
    private val desiredByEnv = HashMap<String, LinkedHashMap<String, DesiredSubscription>>()
    private var quotaSeq = 0L

    fun isRevoked(environmentId: String): Boolean = synchronized(lock) {
        environmentId in revokedEnvs
    }

    fun clearRevocation(environmentId: String): Boolean = synchronized(lock) {
        val clearedLocal = revokedEnvs.remove(environmentId)
        val clearedRust = runCatching { ffi?.clearRevocation(environmentId) ?: false }.getOrDefault(false)
        clearedLocal || clearedRust
    }

    fun attachSocket(environmentId: String, socketId: String): Long =
        attachSocketOrNull(environmentId, socketId)
            ?: error("Cannot attach revoked or invalid RPC socket for env=$environmentId")

    fun attachSocketOrNull(environmentId: String, socketId: String): Long? = synchronized(lock) {
        if (environmentId.isBlank() || socketId.isBlank()) return@synchronized null
        if (environmentId in revokedEnvs) return@synchronized null
        val previousSocket = socketByEnv[environmentId]
        val localFfi = ffi
        val nextEpoch = if (localFfi != null) {
            runCatching { localFfi.attachSocket(environmentId, socketId) }.getOrNull() ?: return@synchronized null
        } else {
            (epochByEnv[environmentId] ?: 0L) + 1L
        }
        epochByEnv[environmentId] = nextEpoch
        socketByEnv[environmentId] = socketId
        if (previousSocket != socketId) {
            pendingQuotaByEnv.remove(environmentId)
        }
        nextEpoch
    }

    fun onSocketClosed(
        environmentId: String,
        socketId: String,
        attachmentEpoch: Long? = null,
        closeCode: Int?,
    ) = synchronized(lock) {
        if (environmentId.isBlank()) return@synchronized
        val activeSocket = socketByEnv[environmentId]
        if (socketId.isNotBlank() && activeSocket != null && activeSocket != socketId) return@synchronized
        val ownEpoch = epochByEnv[environmentId] ?: attachmentEpoch ?: 0L
        socketByEnv.remove(environmentId)
        pendingQuotaByEnv.remove(environmentId)
        val rustRevoked = runCatching {
            ffi?.onSocketClosed(environmentId, socketId, ownEpoch, closeCode) ?: false
        }.getOrDefault(false)
        if (closeCode == WS_CLOSE_REVOKED || rustRevoked) {
            revokedEnvs.add(environmentId)
            desiredByEnv.remove(environmentId)
        }
    }

    fun tryAcquirePendingQuota(environmentId: String): String? = synchronized(lock) {
        if (environmentId.isBlank() || environmentId in revokedEnvs) return@synchronized null
        val bucket = pendingQuotaByEnv.getOrPut(environmentId) { HashSet() }
        if (bucket.size >= effectiveMaxPending) return@synchronized null
        val token = "q-${++quotaSeq}"
        bucket.add(token)
        token
    }

    fun releasePendingQuota(environmentId: String, token: String) = synchronized(lock) {
        val bucket = pendingQuotaByEnv[environmentId] ?: return@synchronized
        bucket.remove(token)
        if (bucket.isEmpty()) pendingQuotaByEnv.remove(environmentId)
    }

    fun registerSubscription(
        scopeId: String,
        environmentId: String,
        socketId: String,
        attachmentEpoch: Long? = null,
        topic: String,
        paramsJson: String?,
        cursor: String?,
    ): ReplayedHostSubscription? = synchronized(lock) {
        if (environmentId.isBlank() || environmentId in revokedEnvs) return@synchronized null
        val bucket = desiredByEnv.getOrPut(environmentId) { LinkedHashMap() }
        if (scopeId.startsWith("thread:") && !bucket.containsKey(scopeId)) {
            val threadKeys = bucket.keys.filter { it.startsWith("thread:") }
            if (threadKeys.size >= MAX_RETAINED_THREAD_SUBSCRIPTIONS_PER_ENV) {
                val evictedKey = threadKeys.first()
                val evicted = bucket.remove(evictedKey)
                evicted?.ffiSubscriptionId?.let { runCatching { ffi?.unsubscribe(it) } }
                runCatching { ffi?.removeScope(evictedKey) }
            }
        }
        val ownEpoch = epochByEnv[environmentId] ?: attachmentEpoch ?: 1L
        val desired = DesiredSubscription(scopeId, environmentId, topic, paramsJson, cursor)
        val rustSub = runCatching {
            ffi?.subscribe(scopeId, environmentId, socketId, ownEpoch, topic, paramsJson, cursor)
        }.onFailure { err ->
            GoatCoreLog.w(
                "RPC coordinator subscribe failed env=$environmentId topic=$topic scopeId=${RpcScopeIdCompactor.compact(scopeId)} epoch=$ownEpoch",
                err,
            )
        }.getOrNull()
        desired.ffiSubscriptionId = rustSub?.subscriptionId
        bucket[scopeId] = desired
        rustSub ?: ReplayedHostSubscription(
            subscriptionId = null,
            scopeId = scopeId,
            environmentId = environmentId,
            topic = topic,
            paramsJson = paramsJson,
            cursor = cursor,
            payloadJson = null,
            fromRustFfi = false,
        )
    }

    fun bindSubscriptionId(environmentId: String, scopeId: String, subscriptionId: String) = synchronized(lock) {
        desiredByEnv[environmentId]?.get(scopeId)?.bridgeSubscriptionId = subscriptionId
    }

    fun subscriptionIdForScope(environmentId: String, scopeId: String): String? = synchronized(lock) {
        val sub = desiredByEnv[environmentId]?.get(scopeId) ?: return@synchronized null
        sub.bridgeSubscriptionId?.takeIf { it.isNotBlank() } ?: sub.ffiSubscriptionId?.takeIf { it.isNotBlank() }
    }

    fun updateSubscriptionCursor(environmentId: String, scopeId: String, cursor: String?) = synchronized(lock) {
        val sub = desiredByEnv[environmentId]?.get(scopeId) ?: return@synchronized
        val normalized = cursor?.takeIf { it.isNotBlank() }
        sub.cursor = normalized
        if (sub.topic == LiveGoatCoreClient.TOPIC_SUBSCRIBE_CARDS) {
            sub.paramsJson = LiveGoatCoreClientRuntimeRouting.buildSubscribeCardsParams(
                cursor = normalized,
                existingParamsJson = sub.paramsJson,
            ).toString()
        }
    }

    fun unregisterSubscription(environmentId: String, subscriptionId: String) = synchronized(lock) {
        val bucket = desiredByEnv[environmentId]
        val matched = bucket?.values?.firstOrNull {
            it.bridgeSubscriptionId == subscriptionId || it.ffiSubscriptionId == subscriptionId
        }
        if (matched != null) {
            bucket.remove(matched.scopeId)
            matched.ffiSubscriptionId?.let { runCatching { ffi?.unsubscribe(it) } }
            runCatching { ffi?.removeScope(matched.scopeId) }
        } else {
            runCatching { ffi?.unsubscribe(subscriptionId) }
        }
    }

    fun removeScope(environmentId: String, scopeId: String) = synchronized(lock) {
        val removed = desiredByEnv[environmentId]?.remove(scopeId)
        removed?.ffiSubscriptionId?.let { runCatching { ffi?.unsubscribe(it) } }
        runCatching { ffi?.removeScope(scopeId) }
    }

    fun clearEnvironmentSubscriptions(environmentId: String) {
        synchronized(lock) {
            val removed = desiredByEnv.remove(environmentId)?.values.orEmpty()
            for (sub in removed) {
                sub.ffiSubscriptionId?.let { runCatching { ffi?.unsubscribe(it) } }
                runCatching { ffi?.removeScope(sub.scopeId) }
            }
        }
    }

    fun replaySubscriptionsForEnvironment(
        environmentId: String,
        socketId: String,
        attachmentEpoch: Long,
    ): List<ReplayedHostSubscription> = synchronized(lock) {
        if (environmentId.isBlank() || environmentId in revokedEnvs) return@synchronized emptyList()
        if (socketByEnv[environmentId] != socketId) return@synchronized emptyList()
        val expectedEpoch = epochByEnv[environmentId] ?: return@synchronized emptyList()
        if (attachmentEpoch != expectedEpoch) return@synchronized emptyList()
        val retained = desiredByEnv[environmentId]?.values?.toList().orEmpty()
        if (retained.isEmpty()) return@synchronized emptyList()
        val localFfi = ffi
        if (localFfi != null) {
            val fromRust = runCatching {
                localFfi.replaySubscriptionsForEnvironment(environmentId, socketId, attachmentEpoch)
            }.getOrNull().orEmpty()
            if (fromRust.isNotEmpty()) {
                val claimed = HashSet<Int>(fromRust.size)
                val matchedFrames = ArrayList<ReplayedHostSubscription>(fromRust.size)
                for (frame in fromRust) {
                    val exactScopeIdx = if (frame.scopeId.isNotEmpty()) {
                        retained.indexOfFirst { it.scopeId == frame.scopeId }
                    } else {
                        -1
                    }
                    val matchedIdx = when {
                        exactScopeIdx >= 0 && exactScopeIdx !in claimed -> exactScopeIdx
                        else -> retained.indices.firstOrNull { i ->
                            i !in claimed && retained[i].topic == frame.topic &&
                                (frame.paramsJson == null || retained[i].paramsJson == frame.paramsJson)
                        } ?: retained.indices.firstOrNull { i -> i !in claimed && retained[i].topic == frame.topic }
                            ?: -1
                    }
                    if (matchedIdx < 0) continue
                    claimed.add(matchedIdx)
                    val meta = retained[matchedIdx]
                    if (!frame.subscriptionId.isNullOrBlank()) {
                        meta.ffiSubscriptionId = frame.subscriptionId
                    }
                    matchedFrames.add(
                        frame.copy(
                            scopeId = frame.scopeId.ifEmpty { meta.scopeId },
                            paramsJson = frame.paramsJson ?: meta.paramsJson,
                            cursor = meta.cursor ?: frame.cursor,
                        ),
                    )
                }
                if (matchedFrames.isNotEmpty()) return@synchronized matchedFrames
            }
        }
        retained.map { sub ->
            ReplayedHostSubscription(
                subscriptionId = sub.bridgeSubscriptionId ?: sub.ffiSubscriptionId,
                scopeId = sub.scopeId,
                environmentId = sub.environmentId,
                topic = sub.topic,
                paramsJson = sub.paramsJson,
                cursor = sub.cursor,
                payloadJson = null,
                fromRustFfi = false,
            )
        }
    }

    companion object {
        const val DEFAULT_MAX_PENDING_PER_ENV: Int = 128
        const val MAX_RETAINED_THREAD_SUBSCRIPTIONS_PER_ENV: Int = 8
        private const val WS_CLOSE_REVOKED: Int = 4401
    }
}
