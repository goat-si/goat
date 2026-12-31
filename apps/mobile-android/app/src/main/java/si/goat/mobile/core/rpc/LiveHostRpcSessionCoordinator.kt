package si.goat.mobile.core.rpc

import si.goat.mobile.core.ffi.DirectHostRpcUniFfi
import si.goat.mobile.core.ffi.RpcScopeIdCompactor
import si.goat.mobile.core.ffi.UniFFIPenSocketProxy
import si.goat.mobile.core.models.GoatCoreLog
import java.util.concurrent.ConcurrentHashMap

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

/**
 * Thread-safe `RS-6` Host RPC coordinator enforcing fair per-environment pending RPC quota
 * (`maxPendingPerEnv = 128`), `4401` revocation latching, epoch-fenced socket attachment, and
 * reconnect subscription replay via Rust `HostRpcClientHandle::replay_subscriptions_for_environment`.
 */
internal class LiveHostRpcSessionCoordinator(
    val maxPendingPerEnv: Int = DEFAULT_MAX_PENDING_PER_ENV,
    ffiAdapter: RustRpcFfiAdapter? = DirectHostRpcUniFfi.tryCreate(maxPendingPerEnv.coerceAtLeast(1)),
) {
    private data class DesiredSubscription(
        val scopeId: String,
        val environmentId: String,
        val topic: String,
        var paramsJson: String?,
        var cursor: String?,
        /** The socket that the first request went out on. */
        val socketId: String = "",
        var ffiSubscriptionId: String? = null,
        var bridgeSubscriptionId: String? = null,
        /** The id the subscriber got; a reconnect gives the scope a new one, but it still ends it with this one. */
        var firstSubscriptionId: String? = null,
    )

    private val lock = Any()
    private val effectiveMaxPending = maxPendingPerEnv.coerceAtLeast(1)
    private val ffi: RustRpcFfiAdapter? = ffiAdapter
    private val epochByEnv = HashMap<String, Long>()
    private val socketByEnv = HashMap<String, String>()
    private val revokedEnvs = HashSet<String>()
    private val pendingQuotaByEnv = HashMap<String, MutableSet<String>>()
    private val desiredByEnv = HashMap<String, LinkedHashMap<String, DesiredSubscription>>()
    /** The id on the wire now to the id the screen got, for screens that only take frames with the id they got. */
    private val screenIdByWireId = ConcurrentHashMap<String, String>()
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
        refusalReason: String? = null,
    ) = synchronized(lock) {
        if (environmentId.isBlank()) return@synchronized
        val activeSocket = socketByEnv[environmentId]
        if (socketId.isNotBlank() && activeSocket != null && activeSocket != socketId) return@synchronized
        val ownEpoch = epochByEnv[environmentId] ?: attachmentEpoch ?: 0L
        socketByEnv.remove(environmentId)
        pendingQuotaByEnv.remove(environmentId)
        // Only "unlisted" removes this phone. Any other 4401 is GOAT quitting, updating or restarting on the host.
        val revoked = closeCode == WS_CLOSE_REVOKED && refusalReason == REFUSAL_UNLISTED
        val rustCloseCode = if (closeCode == WS_CLOSE_REVOKED && !revoked) WS_CLOSE_ABNORMAL else closeCode
        val rustRevoked = runCatching {
            ffi?.onSocketClosed(environmentId, socketId, ownEpoch, rustCloseCode) ?: false
        }.getOrDefault(false)
        if (revoked || rustRevoked) {
            revokedEnvs.add(environmentId)
            desiredByEnv.remove(environmentId)?.values?.forEach(::forgetScreenId)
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
        val desired = DesiredSubscription(scopeId, environmentId, topic, paramsJson, cursor, socketId)
        val rustSub = if (socketId.isBlank()) null else runCatching {
            ffi?.subscribe(scopeId, environmentId, socketId, ownEpoch, topic, paramsJson, cursor)
        }.onFailure { err ->
            GoatCoreLog.w(
                "RPC coordinator subscribe failed env=$environmentId topic=$topic scopeId=${RpcScopeIdCompactor.compact(scopeId)} epoch=$ownEpoch",
                err,
            )
        }.getOrNull()
        desired.ffiSubscriptionId = rustSub?.subscriptionId
        bucket[scopeId]?.let(::forgetScreenId)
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
        desiredByEnv[environmentId]?.get(scopeId)?.let {
            it.bridgeSubscriptionId = subscriptionId
            val firstId = it.firstSubscriptionId ?: subscriptionId.also { id -> it.firstSubscriptionId = id }
            if (it.topic in FIRST_ID_TOPICS) {
                screenIdByWireId.values.remove(firstId)
                if (firstId != subscriptionId) screenIdByWireId[subscriptionId] = firstId
            }
        }
    }

    /** A reconnect gives every subscription a new id. Hands such a screen its frames under the id it knows. */
    fun withScreenSubscriptionId(rawJson: String): String {
        if (screenIdByWireId.isEmpty() || UniFFIPenSocketProxy.extractTopLevelFrameType(rawJson) !in FIRST_ID_FRAMES) return rawJson
        val (wireId, screenId) = screenIdByWireId.entries.firstOrNull { rawJson.contains("\"${it.key}\"") } ?: return rawJson
        return rawJson.replace("\"$wireId\"", "\"$screenId\"")
    }

    fun subscriptionIdForScope(environmentId: String, scopeId: String): String? = synchronized(lock) {
        val sub = desiredByEnv[environmentId]?.get(scopeId) ?: return@synchronized null
        sub.bridgeSubscriptionId?.takeIf { it.isNotBlank() } ?: sub.ffiSubscriptionId?.takeIf { it.isNotBlank() }
    }

    /** The connection that carries a subscription, and the socket it was asked for on. For a computer behind a hub that is the hub. */
    fun carrierOf(subscriptionId: String): Pair<String, String>? = synchronized(lock) {
        desiredByEnv.values.firstNotNullOfOrNull { subs -> subs.values.firstOrNull { it.bridgeSubscriptionId == subscriptionId } }
            ?.let { it.environmentId to it.socketId }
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

    /** Forgets the subscription and returns the id the host knows it by now. */
    fun unregisterSubscription(environmentId: String, subscriptionId: String): String = synchronized(lock) {
        val bucket = desiredByEnv[environmentId]
        // Screens hold bridge ids. Rust's ids here come from another counter with the same "sub-N" form.
        val matched = bucket?.values?.let { subs ->
            subs.firstOrNull { it.bridgeSubscriptionId == subscriptionId }
                ?: subs.firstOrNull { it.firstSubscriptionId == subscriptionId }
                ?: subs.firstOrNull { it.bridgeSubscriptionId == null && it.ffiSubscriptionId == subscriptionId }
        }
        if (matched != null) {
            bucket.remove(matched.scopeId)
            forgetScreenId(matched)
            matched.ffiSubscriptionId?.let { runCatching { ffi?.unsubscribe(it) } }
            runCatching { ffi?.removeScope(matched.scopeId) }
        }
        matched?.bridgeSubscriptionId ?: subscriptionId
    }

    fun removeScope(environmentId: String, scopeId: String) = synchronized(lock) {
        val removed = desiredByEnv[environmentId]?.remove(scopeId)
        removed?.let(::forgetScreenId)
        removed?.ffiSubscriptionId?.let { runCatching { ffi?.unsubscribe(it) } }
        runCatching { ffi?.removeScope(scopeId) }
    }

    fun clearEnvironmentSubscriptions(environmentId: String) {
        synchronized(lock) {
            val removed = desiredByEnv.remove(environmentId)?.values.orEmpty()
            for (sub in removed) {
                forgetScreenId(sub)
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
        // A live picture asks for its own stream when its machine is back. A second one here would never be shown or ended.
        val retained = desiredByEnv[environmentId]?.values?.filter { it.topic != "subscribe_preview_frames" }.orEmpty()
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
                // Subscriptions made while the host was away are not known to Rust yet.
                val waiting = retained.filterIndexed { i, _ -> i !in claimed }.map(::replayOf)
                if (matchedFrames.isNotEmpty()) return@synchronized matchedFrames + waiting
            }
        }
        retained.map(::replayOf)
    }

    private fun forgetScreenId(sub: DesiredSubscription) {
        sub.firstSubscriptionId?.let { screenIdByWireId.values.remove(it) }
    }

    private fun replayOf(sub: DesiredSubscription) = ReplayedHostSubscription(
        subscriptionId = sub.bridgeSubscriptionId ?: sub.ffiSubscriptionId,
        scopeId = sub.scopeId,
        environmentId = sub.environmentId,
        topic = sub.topic,
        paramsJson = sub.paramsJson,
        cursor = sub.cursor,
        payloadJson = null,
        fromRustFfi = false,
    )

    companion object {
        const val DEFAULT_MAX_PENDING_PER_ENV: Int = 128
        const val MAX_RETAINED_THREAD_SUBSCRIPTIONS_PER_ENV: Int = 8
        private const val WS_CLOSE_REVOKED: Int = 4401
        private const val WS_CLOSE_ABNORMAL: Int = 1006
        const val REFUSAL_UNLISTED: String = "unlisted"
        internal val FIRST_ID_TOPICS = setOf("subscribe_thread_groups", "subscribe_attention", "subscribe_storage_cleanup")
        private val FIRST_ID_FRAMES = setOf("thread_groups", "attention", "storage_cleanup_report", "storage_cleanup_run")
    }
}
