package si.goat.mobile.core

import kotlinx.coroutines.CancellableContinuation
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.withTimeoutOrNull
import org.json.JSONArray
import org.json.JSONObject
import kotlin.coroutines.resume

/**
 * Host-isolated RPC request/response multiplexer for [LiveGoatCoreClientRuntime], with:
 * - Single-flight deduplication for concurrent identical read-only RPCs (`read_page`,
 *   `terminal_list`, `search_threads`, `query_usage`, `list_*`, `get_*`, etc.) so N concurrent
 *   callers share 1 wire request without cancelling remaining followers when one caller cancels.
 * - Bounded early-response buffering (max 128) and per-environment disconnect failure cleanup.
 */
internal class LiveGoatCoreClientRpc(
    private val bridge: NativeClientBridge,
    private val resolveAttachedSocket: (String?) -> LiveGoatCoreClientRuntime.AttachedSocket?,
    private val clockMs: () -> Long,
) {
    private data class ReadFlightKey(
        val environmentId: String,
        val socketId: String,
        val attachmentEpoch: Long,
        val canonicalMethod: String,
        val canonicalParams: String,
    )

    private sealed interface PendingWaiter {
        val environmentId: String
        fun complete(result: CoreValueResult<String>)

        class Single(
            override val environmentId: String,
            val continuation: CancellableContinuation<CoreValueResult<String>>,
        ) : PendingWaiter {
            override fun complete(result: CoreValueResult<String>) {
                if (continuation.isActive) continuation.resume(result)
            }
        }

        class SharedRead(
            override val environmentId: String,
            val key: ReadFlightKey,
            val deferred: CompletableDeferred<CoreValueResult<String>> = CompletableDeferred(),
            var reqId: String? = null,
            var activeWaiters: Int = 0,
        ) : PendingWaiter {
            override fun complete(result: CoreValueResult<String>) {
                deferred.complete(result)
            }
        }
    }

    private val lock = Any()
    private val pendingRpcs = LinkedHashMap<String, PendingWaiter>()
    private val earlyRpcResponses = LinkedHashMap<String, CoreValueResult<String>>()
    private val inFlightReads = LinkedHashMap<ReadFlightKey, PendingWaiter.SharedRead>()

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
            if (pending is PendingWaiter.SharedRead) {
                if (inFlightReads[pending.key] === pending) {
                    inFlightReads.remove(pending.key)
                }
            } else if (pending == null) {
                if (earlyRpcResponses.size >= MAX_EARLY_RPC_RESPONSES) {
                    earlyRpcResponses.keys.firstOrNull()?.let { earlyRpcResponses.remove(it) }
                }
                earlyRpcResponses[change.requestId] = result
            }
            pending
        }
        waiter?.complete(result)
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
        if (isSingleFlightReadMethod(method, canonicalMethod)) {
            return performSingleFlightReadRpc(attached, canonicalMethod, params, clientRequestId, timeoutMs)
        }
        return performDirectRpc(attached, canonicalMethod, params, clientRequestId, timeoutMs)
    }

    private suspend fun performSingleFlightReadRpc(
        attached: LiveGoatCoreClientRuntime.AttachedSocket,
        canonicalMethod: String,
        params: JSONObject,
        clientRequestId: String?,
        timeoutMs: Long,
    ): CoreValueResult<String> {
        val key = ReadFlightKey(
            environmentId = attached.environmentId,
            socketId = attached.socketId,
            attachmentEpoch = attached.attachmentEpoch,
            canonicalMethod = canonicalMethod,
            canonicalParams = canonicalJsonString(params),
        )
        var isLeader = false
        val flight = synchronized(lock) {
            val existing = inFlightReads[key]
            if (existing != null && !existing.deferred.isCompleted) {
                existing.activeWaiters += 1
                existing
            } else {
                isLeader = true
                PendingWaiter.SharedRead(
                    environmentId = attached.environmentId,
                    key = key,
                    activeWaiters = 1,
                ).also { inFlightReads[key] = it }
            }
        }

        if (isLeader) {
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
                val failure = CoreValueResult.Failure(
                    "Failed to send '$canonicalMethod' (${error::class.simpleName}).",
                    isUnavailable = true,
                )
                finishFlight(flight, failure)
                return failure
            }

            val reqId = outbound.requestId?.takeIf { it.isNotBlank() }
            if (reqId == null) {
                val failure = CoreValueResult.Failure("The host request could not be confirmed.", isUnavailable = true)
                finishFlight(flight, failure)
                return failure
            }

            val early = synchronized(lock) {
                flight.reqId = reqId
                val existing = earlyRpcResponses.remove(reqId)
                if (flight.deferred.isCompleted) {
                    if (inFlightReads[key] === flight) inFlightReads.remove(key)
                    null
                } else if (existing != null) {
                    if (inFlightReads[key] === flight) inFlightReads.remove(key)
                    existing
                } else {
                    pendingRpcs[reqId] = flight
                    null
                }
            }
            if (early != null) {
                flight.complete(early)
            }
        }

        return try {
            val awaited = withTimeoutOrNull(timeoutMs) { flight.deferred.await() }
            if (awaited != null) {
                awaited
            } else {
                CoreValueResult.Failure("Request '$canonicalMethod' timed out.", isUnavailable = true)
            }
        } finally {
            val cancelledReqId = synchronized(lock) {
                flight.activeWaiters = (flight.activeWaiters - 1).coerceAtLeast(0)
                if (flight.activeWaiters == 0 && !flight.deferred.isCompleted) {
                    if (inFlightReads[key] === flight) inFlightReads.remove(key)
                    flight.reqId?.takeIf { id -> pendingRpcs[id] === flight }?.also { id ->
                        pendingRpcs.remove(id)
                    }
                } else {
                    null
                }
            }
            if (cancelledReqId != null) {
                runCatching { bridge.cancelRpcRequest(cancelledReqId) }
            }
        }
    }

    private fun finishFlight(flight: PendingWaiter.SharedRead, result: CoreValueResult<String>) {
        synchronized(lock) {
            if (inFlightReads[flight.key] === flight) inFlightReads.remove(flight.key)
            flight.reqId?.let { id ->
                if (pendingRpcs[id] === flight) pendingRpcs.remove(id)
            }
        }
        flight.complete(result)
    }

    private suspend fun performDirectRpc(
        attached: LiveGoatCoreClientRuntime.AttachedSocket,
        canonicalMethod: String,
        params: JSONObject,
        clientRequestId: String?,
        timeoutMs: Long,
    ): CoreValueResult<String> {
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
                        pendingRpcs[reqId] = PendingWaiter.Single(attached.environmentId, cont)
                    }
                    existing
                }
                if (early != null && cont.isActive) {
                    cont.resume(early)
                } else {
                    cont.invokeOnCancellation {
                        val removed = synchronized(lock) { pendingRpcs.remove(reqId) }
                        if (removed != null) {
                            runCatching { bridge.cancelRpcRequest(reqId) }
                        }
                    }
                }
            }
        }
        if (awaited == null) {
            val removed = synchronized(lock) { pendingRpcs.remove(reqId) }
            if (removed != null) {
                runCatching { bridge.cancelRpcRequest(reqId) }
            }
            return CoreValueResult.Failure("Request '$canonicalMethod' timed out.", isUnavailable = true)
        }
        return awaited
    }

    fun failPendingRpcsForEnvironment(environmentId: String, message: String) {
        val (matching, cancelledIds) = synchronized(lock) {
            val toFail = LinkedHashSet<PendingWaiter>()
            val toCancel = ArrayList<String>()
            val iterator = pendingRpcs.entries.iterator()
            while (iterator.hasNext()) {
                val entry = iterator.next()
                if (entry.value.environmentId == environmentId) {
                    toFail.add(entry.value)
                    toCancel.add(entry.key)
                    iterator.remove()
                }
            }
            val flightIter = inFlightReads.entries.iterator()
            while (flightIter.hasNext()) {
                val entry = flightIter.next()
                if (entry.value.environmentId == environmentId) {
                    toFail.add(entry.value)
                    iteratorOrReqId(entry.value)?.let { toCancel.add(it) }
                    flightIter.remove()
                }
            }
            toFail.toList() to toCancel.distinct()
        }
        for (reqId in cancelledIds) {
            runCatching { bridge.cancelRpcRequest(reqId) }
        }
        val failure = CoreValueResult.Failure(message, isUnavailable = true)
        for (waiter in matching) {
            waiter.complete(failure)
        }
    }

    private fun iteratorOrReqId(flight: PendingWaiter.SharedRead): String? = flight.reqId

    companion object {
        const val DEFAULT_RPC_TIMEOUT_MS: Long = 15_000L
        private const val MAX_EARLY_RPC_RESPONSES: Int = 128

        private val SINGLE_FLIGHT_READ_METHODS: Set<String> = setOf(
            "read_page",
            "terminal_list",
            "search_threads",
            "query_usage",
            "list_refs",
            "git_status",
            "git_diff",
            "git_log",
            "git_list_branches",
            "git_list_refs",
            "list_files",
            "read_file",
            "search_files",
            "diff_snapshot",
            "diff_file",
            "diff_review_comments",
            "pull_request_list",
            "pull_request_get",
            "pull_request_linked_threads",
            "memory_list_files",
            "memory_read_file",
            "get_machine_new_thread_options",
            "list_artifacts",
            "get_artifact",
            "read_artifact_text",
            "list_turn_artifacts",
            "list_notes",
            "read_note",
            "list_bots",
            "get_bot_roster",
            "list_scheduled_tasks",
            "list_routines",
            "list_automations",
        )

        internal fun isSingleFlightReadMethod(rawMethod: String, canonicalMethod: String): Boolean =
            rawMethod in SINGLE_FLIGHT_READ_METHODS || canonicalMethod in SINGLE_FLIGHT_READ_METHODS

        internal fun canonicalJsonString(obj: JSONObject): String {
            val sb = StringBuilder(64)
            appendCanonicalJson(sb, obj)
            return sb.toString()
        }

        private fun appendCanonicalJson(sb: StringBuilder, value: Any?) {
            when (value) {
                null, JSONObject.NULL -> sb.append("null")
                is JSONObject -> {
                    sb.append('{')
                    val keys = ArrayList<String>(value.length())
                    val iter = value.keys()
                    while (iter.hasNext()) keys.add(iter.next())
                    keys.sort()
                    for (i in keys.indices) {
                        if (i > 0) sb.append(',')
                        sb.append(JSONObject.quote(keys[i])).append(':')
                        appendCanonicalJson(sb, value.opt(keys[i]))
                    }
                    sb.append('}')
                }
                is JSONArray -> {
                    sb.append('[')
                    for (i in 0 until value.length()) {
                        if (i > 0) sb.append(',')
                        appendCanonicalJson(sb, value.opt(i))
                    }
                    sb.append(']')
                }
                is String -> sb.append(JSONObject.quote(value))
                else -> sb.append(value.toString())
            }
        }
    }
}
