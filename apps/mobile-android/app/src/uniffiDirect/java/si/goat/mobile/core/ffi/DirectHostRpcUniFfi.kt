package si.goat.mobile.core.ffi

import expo.modules.goatpenrs.core.FfiStreamTopic
import expo.modules.goatpenrs.core.HostRpcClientHandle
import expo.modules.goatpenrs.core.defaultRpcSessionConfig
import org.json.JSONObject
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.ReplayedHostSubscription
import si.goat.mobile.core.rpc.RustRpcFfiAdapter

/**
 * Direct compile-time UniFFI adapter (zero reflection, 100% R8-safe) for `HostRpcClientHandle`.
 */
internal object DirectHostRpcUniFfi {
    const val IS_DIRECT_COMPILED: Boolean = true

    fun tryCreate(maxPendingPerEnv: Int): RustRpcFfiAdapter? {
        if (!DirectNativeClientUniFfi.isAvailable()) return null
        val bounded = maxPendingPerEnv.coerceAtLeast(1)
        return try {
            val cfg = defaultRpcSessionConfig().copy(maxPendingPerEnv = bounded.toUInt())
            val handle = HostRpcClientHandle.withConfig(cfg)
            DirectHostRpcAdapter(handle, bounded)
        } catch (_: LinkageError) {
            null
        } catch (_: Throwable) {
            null
        }
    }

    // ---- Wave 19-A rpc_ffi free functions ----

    fun defaultRemoteCommandGateFlags(): RustRemoteCommandGateFlags? =
        DirectWave19RoutingAndDeliveryUniFfi.defaultRemoteCommandGateFlags()

    fun allSupportedRemoteCommandGateFlags(): RustRemoteCommandGateFlags? =
        DirectWave19RoutingAndDeliveryUniFfi.allSupportedRemoteCommandGateFlags()

    fun buildRoutedRpcEnvelope(
        method: String,
        paramsJson: String,
        targetNodeId: String,
        transportEnvId: String,
        reqId: String,
        clientRequestId: String?,
    ): RustRoutedRpcResult = DirectWave19RoutingAndDeliveryUniFfi.buildRoutedRpcEnvelope(
        method, paramsJson, targetNodeId, transportEnvId, reqId, clientRequestId,
    )

    fun buildRoutedRpcEnvelopeWithGates(
        method: String,
        paramsJson: String,
        targetNodeId: String,
        targetMachineName: String?,
        transportEnvId: String,
        reqId: String,
        clientRequestId: String?,
        gateFlags: RustRemoteCommandGateFlags?,
    ): RustRoutedRpcResult = DirectWave19RoutingAndDeliveryUniFfi.buildRoutedRpcEnvelopeWithGates(
        method, paramsJson, targetNodeId, targetMachineName, transportEnvId, reqId, clientRequestId, gateFlags,
    )

    private class DirectHostRpcAdapter(
        private val handle: HostRpcClientHandle,
        private val maxPendingPerEnv: Int,
    ) : RustRpcFfiAdapter {
        override fun configuredMaxPendingPerEnv(): Int = maxPendingPerEnv

        override fun attachSocket(environmentId: String, socketId: String): Long =
            handle.attachSocket(environmentId, socketId).attachmentEpoch.toLong()

        override fun clearRevocation(environmentId: String): Boolean =
            handle.clearRevocation(environmentId)

        override fun onSocketClosed(
            environmentId: String,
            socketId: String,
            attachmentEpoch: Long,
            closeCode: Int?,
        ): Boolean = handle.onSocketClosed(
            environmentId = environmentId,
            socketId = socketId,
            attachmentEpoch = attachmentEpoch.coerceAtLeast(0L).toULong(),
            closeCode = closeCode?.coerceIn(0, UShort.MAX_VALUE.toInt())?.toUShort(),
        ).revoked

        override fun subscribe(
            scopeId: String,
            environmentId: String,
            socketId: String,
            attachmentEpoch: Long,
            topic: String,
            paramsJson: String?,
            cursor: String?,
        ): ReplayedHostSubscription {
            val compactScopeId = RpcScopeIdCompactor.compact(scopeId)
            val ffiTopic = FfiStreamTopic(environmentId = environmentId, topic = topic, cursor = cursor)
            val raw = handle.subscribe(
                scopeId = compactScopeId,
                socketId = socketId,
                attachmentEpoch = attachmentEpoch.coerceAtLeast(0L).toULong(),
                topic = ffiTopic,
                paramsJson = paramsJson,
            )
            return ReplayedHostSubscription(
                subscriptionId = raw.subscriptionId,
                scopeId = scopeId,
                environmentId = environmentId,
                topic = topic,
                paramsJson = paramsJson,
                cursor = cursor,
                payloadJson = raw.payloadJson,
                fromRustFfi = true,
            )
        }

        override fun unsubscribe(subscriptionId: String): String? =
            handle.unsubscribe(subscriptionId)?.payloadJson

        override fun removeScope(scopeId: String) {
            val compactScopeId = RpcScopeIdCompactor.compact(scopeId)
            runCatching { handle.removeScope(compactScopeId) }
        }

        override fun replaySubscriptionsForEnvironment(
            environmentId: String,
            socketId: String,
            attachmentEpoch: Long,
        ): List<ReplayedHostSubscription> {
            val list = handle.replaySubscriptionsForEnvironment(
                environmentId = environmentId,
                socketId = socketId,
                attachmentEpoch = attachmentEpoch.coerceAtLeast(0L).toULong(),
            )
            return list.map { raw ->
                val payload = raw.payloadJson
                val parsed = runCatching { JSONObject(payload) }.getOrNull()
                val topic = parsed?.optString("type", "").orEmpty()
                val envId = raw.environmentId.ifBlank { environmentId }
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
                    subscriptionId = raw.subscriptionId,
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
    }
}
