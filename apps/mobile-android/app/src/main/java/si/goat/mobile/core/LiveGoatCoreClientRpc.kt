package si.goat.mobile.core

import kotlinx.coroutines.CancellableContinuation
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.withTimeoutOrNull
import org.json.JSONObject
import kotlin.coroutines.resume

/**
 * Host-isolated RPC request/response multiplexer for [LiveGoatCoreClientRuntime], with bounded
 * early-response buffering (max 128) and per-environment disconnect failure cleanup.
 */
internal class LiveGoatCoreClientRpc(
    private val bridge: NativeClientBridge,
    private val resolveAttachedSocket: (String?) -> LiveGoatCoreClientRuntime.AttachedSocket?,
    private val clockMs: () -> Long,
) {
    private data class PendingRpc(
        val environmentId: String,
        val continuation: CancellableContinuation<CoreValueResult<String>>,
    )

    private val lock = Any()
    private val pendingRpcs = LinkedHashMap<String, PendingRpc>()
    private val earlyRpcResponses = LinkedHashMap<String, CoreValueResult<String>>()

    fun handleRpcResponse(change: NativeClientChange) {
        val result: CoreValueResult<String> = if (change.ok) {
            CoreValueResult.Success(change.resultJson ?: "{}")
        } else {
            val codeSuffix = change.errorCode?.let { " (code $it)" }.orEmpty()
            CoreValueResult.Failure(
                message = "Host rejected '${change.method}'$codeSuffix.",
                errorCode = change.errorCode?.toString(),
            )
        }
        val waiter = synchronized(lock) {
            val pending = pendingRpcs.remove(change.requestId)
            if (pending == null) {
                if (earlyRpcResponses.size >= MAX_EARLY_RPC_RESPONSES) {
                    earlyRpcResponses.keys.firstOrNull()?.let { earlyRpcResponses.remove(it) }
                }
                earlyRpcResponses[change.requestId] = result
            }
            pending
        }
        if (waiter != null && waiter.continuation.isActive) {
            waiter.continuation.resume(result)
        }
    }

    suspend fun performCanonicalRpc(
        explicitEnvironmentId: String?,
        method: String,
        params: JSONObject,
        clientRequestId: String?,
        timeoutMs: Long = DEFAULT_RPC_TIMEOUT_MS,
    ): CoreValueResult<String> {
        val attached = resolveAttachedSocket(explicitEnvironmentId)
            ?: return CoreValueResult.Failure("Host is not connected.", isUnavailable = true)

        val canonicalMethod = bridge.canonicalHostWsMethod(method)
        val outbound = try {
            bridge.sendRpcRequest(
                environmentId = attached.environmentId,
                method = canonicalMethod,
                paramsJson = params.toString(),
                socketId = attached.socketId,
                attachmentEpoch = attached.attachmentEpoch,
                clientRequestId = clientRequestId,
                timeoutMs = timeoutMs,
                sendViaPen = true,
                nowMs = clockMs(),
            )
        } catch (error: Throwable) {
            return CoreValueResult.Failure(
                "Failed to send '$canonicalMethod' (${error::class.simpleName}).",
                isUnavailable = true,
            )
        }

        val reqId = outbound.requestId?.takeIf { it.isNotBlank() }
            ?: return CoreValueResult.Failure("The host request could not be confirmed.", isUnavailable = true)
        val awaited = withTimeoutOrNull(timeoutMs) {
            suspendCancellableCoroutine<CoreValueResult<String>> { cont ->
                val early = synchronized(lock) {
                    val existing = earlyRpcResponses.remove(reqId)
                    if (existing == null) {
                        pendingRpcs[reqId] = PendingRpc(attached.environmentId, cont)
                    }
                    existing
                }
                if (early != null && cont.isActive) {
                    cont.resume(early)
                } else {
                    cont.invokeOnCancellation {
                        synchronized(lock) { pendingRpcs.remove(reqId) }
                    }
                }
            }
        }
        if (awaited == null) {
            synchronized(lock) { pendingRpcs.remove(reqId) }
            return CoreValueResult.Failure("Request '$canonicalMethod' timed out.", isUnavailable = true)
        }
        return awaited
    }

    fun failPendingRpcsForEnvironment(environmentId: String, message: String) {
        val matching = synchronized(lock) {
            val toFail = mutableListOf<PendingRpc>()
            val iterator = pendingRpcs.entries.iterator()
            while (iterator.hasNext()) {
                val entry = iterator.next()
                if (entry.value.environmentId == environmentId) {
                    toFail.add(entry.value)
                    iterator.remove()
                }
            }
            toFail
        }
        val failure = CoreValueResult.Failure(message, isUnavailable = true)
        for (waiter in matching) {
            if (waiter.continuation.isActive) waiter.continuation.resume(failure)
        }
    }

    companion object {
        const val DEFAULT_RPC_TIMEOUT_MS: Long = 15_000L
        private const val MAX_EARLY_RPC_RESPONSES: Int = 128
    }
}
