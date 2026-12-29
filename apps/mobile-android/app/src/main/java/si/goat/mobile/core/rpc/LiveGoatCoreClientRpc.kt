package si.goat.mobile.core.rpc

import kotlinx.coroutines.CancellableContinuation
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.withTimeoutOrNull
import org.json.JSONArray
import org.json.JSONObject
import java.util.Locale
import java.util.concurrent.ConcurrentHashMap
import kotlin.coroutines.resume
import si.goat.mobile.core.ffi.NativeClientBridge
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.ffi.RustRemoteCommandGateFlags
import si.goat.mobile.core.ffi.Wave2DirectCorePlatformUniFfi
import si.goat.mobile.core.models.GoatCoreLog
import si.goat.mobile.features.devtools.CoreValueResult

/**
 * Host-isolated RPC multiplexer with R-19A routed envelope/gate enforcement (`MobileWireFfi`),
 * single-flight read deduplication, bounded early-response buffering, and disconnect cleanup.
 */
internal class LiveGoatCoreClientRpc(
    private val bridge: NativeClientBridge,
    private val resolveAttachedSocket: (String?) -> LiveGoatCoreClientRuntime.AttachedSocket?,
    private val clockMs: () -> Long,
) {
    private data class ReadFlightKey(
        val environmentId: String, val socketId: String, val attachmentEpoch: Long,
        val canonicalMethod: String, val canonicalParams: String,
    )

    private sealed interface PendingWaiter {
        val environmentId: String
        fun complete(result: CoreValueResult<String>)
        class Single(override val environmentId: String, val cont: CancellableContinuation<CoreValueResult<String>>) : PendingWaiter {
            override fun complete(result: CoreValueResult<String>) { if (cont.isActive) cont.resume(result) }
        }
        class SharedRead(
            override val environmentId: String, val key: ReadFlightKey,
            val deferred: CompletableDeferred<CoreValueResult<String>> = CompletableDeferred(),
            var reqId: String? = null, var activeWaiters: Int = 0,
        ) : PendingWaiter {
            override fun complete(result: CoreValueResult<String>) { deferred.complete(result) }
        }
    }

    private val lock = Any()
    private val pendingRpcs = LinkedHashMap<String, PendingWaiter>()
    private val earlyRpcResponses = LinkedHashMap<String, CoreValueResult<String>>()
    private val inFlightReads = LinkedHashMap<ReadFlightKey, PendingWaiter.SharedRead>()
    private val hostGateFlagsByEnv = ConcurrentHashMap<String, RustRemoteCommandGateFlags>()

    fun setHostGateFlags(environmentId: String, flags: RustRemoteCommandGateFlags) {
        if (environmentId.isNotBlank()) hostGateFlagsByEnv[environmentId] = flags
    }

    fun hostGateFlagsFor(environmentId: String): RustRemoteCommandGateFlags? = hostGateFlagsByEnv[environmentId]

    fun clearHostGateFlags(environmentId: String) { hostGateFlagsByEnv.remove(environmentId) }

    fun updateGateFlagsFromHostStatusJson(environmentId: String, hostStatusJson: String): RustRemoteCommandGateFlags? {
        if (environmentId.isBlank()) return null
        return MobileWireFfi.parseRemoteGateFlagsJson(hostStatusJson)?.also { hostGateFlagsByEnv[environmentId] = it }
    }

    fun handleRpcResponse(change: NativeClientChange) {
        val result: CoreValueResult<String> = if (change.ok) {
            CoreValueResult.Success(change.resultJson ?: "{}")
        } else {
            val code = change.effectiveErrorCode
            // The person reads plain words; the method and code stay here and on the result.
            GoatCoreLog.w("rpc ${change.method} failed (code=${code ?: "none"}, hostMessage=${!change.errorMessage.isNullOrBlank()})")
            CoreValueResult.Failure(formatUserFacingHostRejection(change.method, code, change.errorMessage), errorCode = code)
        }
        val waiter = synchronized(lock) {
            val pending = pendingRpcs.remove(change.requestId)
            if (pending is PendingWaiter.SharedRead) {
                if (inFlightReads[pending.key] === pending) inFlightReads.remove(pending.key)
            } else if (pending == null) {
                if (earlyRpcResponses.size >= MAX_EARLY_RPC_RESPONSES) earlyRpcResponses.keys.firstOrNull()?.let(earlyRpcResponses::remove)
                earlyRpcResponses[change.requestId] = result
            }
            pending
        }
        waiter?.complete(result)
    }

    suspend fun performRoutedRpc(
        targetEnvironmentId: String,
        targetMachineName: String?,
        transportEnvironmentId: String?,
        method: String,
        params: JSONObject,
        clientRequestId: String?,
        timeoutMs: Long = DEFAULT_RPC_TIMEOUT_MS,
    ): CoreValueResult<String> {
        val attached = resolveAttachedSocket(transportEnvironmentId ?: targetEnvironmentId)
            ?: return CoreValueResult.Failure("Host is not connected.", isUnavailable = true)
        val canonicalMethod = bridge.canonicalHostWsMethod(method)
        val wireParams = when (
            val prep = MobileWireFfi.prepareRoutedRpcParams(
                method = canonicalMethod, params = params, targetNodeId = targetEnvironmentId,
                targetMachineName = targetMachineName, transportEnvId = attached.environmentId,
                clientRequestId = clientRequestId, gateFlags = hostGateFlagsByEnv[attached.environmentId],
            )
        ) {
            is RoutedRpcParamsOutcome.Allowed -> prep.wireParams
            is RoutedRpcParamsOutcome.Rejected -> return CoreValueResult.Failure(
                prep.reason, isUnavailable = prep.code == "local_ui_only" || prep.code == "unavailable", errorCode = prep.code,
            )
        }
        return dispatchValidated(attached, method, canonicalMethod, wireParams, clientRequestId, timeoutMs)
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
        val wireParams = validateWireParams(attached.environmentId, canonicalMethod, params, clientRequestId)
        return when (wireParams) {
            is RoutedRpcParamsOutcome.Allowed -> dispatchValidated(attached, method, canonicalMethod, wireParams.wireParams, clientRequestId, timeoutMs)
            is RoutedRpcParamsOutcome.Rejected -> CoreValueResult.Failure(
                wireParams.reason,
                isUnavailable = wireParams.code == "local_ui_only" || wireParams.code == "unavailable",
                errorCode = wireParams.code,
            )
        }
    }

    private fun validateWireParams(
        transportEnvId: String, canonicalMethod: String, params: JSONObject, clientRequestId: String?,
    ): RoutedRpcParamsOutcome {
        if (!params.has("machine")) {
            return MobileWireFfi.validateCommonParams(params) ?: RoutedRpcParamsOutcome.Allowed(params)
        }
        if (canonicalMethod == "desktop_screen_attach") {
            return MobileWireFfi.validateCommonParams(params) ?: RoutedRpcParamsOutcome.Allowed(params)
        }
        if (params.isNull("machine")) {
            return RoutedRpcParamsOutcome.Rejected("invalid_request", "params.machine must be a { nodeId, name } object.")
        }
        val machine = params.optJSONObject("machine")
            ?: return RoutedRpcParamsOutcome.Rejected("invalid_request", "params.machine must be a { nodeId, name } object.")
        val rawNodeId = machine.opt("nodeId") as? String
            ?: return RoutedRpcParamsOutcome.Rejected("invalid_request", "params.machine.nodeId must be a string.")
        val rawName = if (machine.has("name")) {
            machine.opt("name") as? String
                ?: return RoutedRpcParamsOutcome.Rejected("invalid_request", "params.machine.name must be a string.")
        } else null
        return MobileWireFfi.prepareRoutedRpcParams(
            method = canonicalMethod, params = params, targetNodeId = rawNodeId.trim(),
            targetMachineName = rawName?.trim()?.ifEmpty { null }, transportEnvId = transportEnvId,
            clientRequestId = clientRequestId, gateFlags = hostGateFlagsByEnv[transportEnvId],
        )
    }

    private suspend fun dispatchValidated(
        attached: LiveGoatCoreClientRuntime.AttachedSocket, rawMethod: String, canonicalMethod: String,
        params: JSONObject, clientRequestId: String?, requestedTimeoutMs: Long,
    ): CoreValueResult<String> {
        val timeoutMs = maxOf(requestedTimeoutMs, SLOW_METHOD_TIMEOUT_MS[canonicalMethod] ?: 0L)
        return if (isSingleFlightReadMethod(rawMethod, canonicalMethod)) {
            performSingleFlightReadRpc(attached, canonicalMethod, params, clientRequestId, timeoutMs)
        } else {
            performDirectRpc(attached, canonicalMethod, params, clientRequestId, timeoutMs)
        }
    }

    private fun sendBridgeRequest(
        attached: LiveGoatCoreClientRuntime.AttachedSocket, canonicalMethod: String,
        params: JSONObject, clientRequestId: String?, timeoutMs: Long,
    ): Pair<String?, CoreValueResult.Failure?> {
        val outbound = try {
            bridge.sendRpcRequest(
                environmentId = attached.environmentId, method = canonicalMethod, paramsJson = params.toString(),
                socketId = attached.socketId, attachmentEpoch = attached.attachmentEpoch,
                clientRequestId = clientRequestId, timeoutMs = timeoutMs, sendViaPen = true, nowMs = clockMs(),
            )
        } catch (error: Throwable) {
            // Only the class: the message of a native error can quote the request.
            GoatCoreLog.w("rpc $canonicalMethod could not be sent (" + error::class.java.name + ")")
            return null to CoreValueResult.Failure(formatUserFacingRpcTransportError(error, canonicalMethod), isUnavailable = true)
        }
        val reqId = outbound.requestId?.takeIf { it.isNotBlank() }
            ?: return null to CoreValueResult.Failure(notConfirmed(canonicalMethod), isUnavailable = true)
        return reqId to null
    }

    private suspend fun performSingleFlightReadRpc(
        attached: LiveGoatCoreClientRuntime.AttachedSocket, canonicalMethod: String,
        params: JSONObject, clientRequestId: String?, timeoutMs: Long,
    ): CoreValueResult<String> {
        val key = ReadFlightKey(attached.environmentId, attached.socketId, attached.attachmentEpoch, canonicalMethod, canonicalJsonString(params))
        val patience = currentCoroutineContext()[RpcPatience]
        var isLeader = false
        val flight = synchronized(lock) {
            val existing = inFlightReads[key]
            if (existing != null && !existing.deferred.isCompleted) {
                existing.activeWaiters += 1; existing
            } else {
                isLeader = true
                PendingWaiter.SharedRead(attached.environmentId, key, activeWaiters = 1).also { inFlightReads[key] = it }
            }
        }
        if (isLeader) {
            // The native client drops an answer that comes after its own limit, so it gets the longest one.
            val (reqId, sendErr) = sendBridgeRequest(attached, canonicalMethod, params, clientRequestId, maxOf(timeoutMs, patience?.maxMs ?: 0L))
            if (sendErr != null || reqId == null) {
                val failure = sendErr ?: CoreValueResult.Failure(notConfirmed(canonicalMethod), isUnavailable = true)
                finishFlight(flight, failure)
                return failure
            }
            val early = synchronized(lock) {
                flight.reqId = reqId
                val existing = earlyRpcResponses.remove(reqId)
                if (flight.deferred.isCompleted || existing != null) {
                    if (inFlightReads[key] === flight) inFlightReads.remove(key)
                    if (flight.deferred.isCompleted) null else existing
                } else {
                    pendingRpcs[reqId] = flight; null
                }
            }
            if (early != null) flight.complete(early)
        }
        return try {
            withTimeoutOrNull(timeoutMs) { flight.deferred.await() }
                ?: patience?.awaitLonger(timeoutMs) { flight.deferred.await() }
                ?: CoreValueResult.Failure(timeoutMessage(canonicalMethod, timeoutMs), isUnavailable = true, errorCode = RPC_OUTCOME_UNKNOWN)
        } finally {
            val cancelledReqId = synchronized(lock) {
                flight.activeWaiters = (flight.activeWaiters - 1).coerceAtLeast(0)
                if (flight.activeWaiters == 0 && !flight.deferred.isCompleted) {
                    if (inFlightReads[key] === flight) inFlightReads.remove(key)
                    flight.reqId?.takeIf { pendingRpcs[it] === flight }?.also(pendingRpcs::remove)
                } else null
            }
            cancelledReqId?.let { runCatching { bridge.cancelRpcRequest(it) } }
        }
    }

    private fun finishFlight(flight: PendingWaiter.SharedRead, result: CoreValueResult<String>) {
        synchronized(lock) {
            if (inFlightReads[flight.key] === flight) inFlightReads.remove(flight.key)
            flight.reqId?.let { if (pendingRpcs[it] === flight) pendingRpcs.remove(it) }
        }
        flight.complete(result)
    }

    private suspend fun performDirectRpc(
        attached: LiveGoatCoreClientRuntime.AttachedSocket, canonicalMethod: String,
        params: JSONObject, clientRequestId: String?, timeoutMs: Long,
    ): CoreValueResult<String> {
        val (reqId, sendErr) = sendBridgeRequest(attached, canonicalMethod, params, clientRequestId, timeoutMs)
        if (sendErr != null || reqId == null) return sendErr ?: CoreValueResult.Failure(notConfirmed(canonicalMethod), isUnavailable = true)
        val awaited = withTimeoutOrNull(timeoutMs) {
            suspendCancellableCoroutine<CoreValueResult<String>> { cont ->
                val early = synchronized(lock) {
                    earlyRpcResponses.remove(reqId) ?: run { pendingRpcs[reqId] = PendingWaiter.Single(attached.environmentId, cont); null }
                }
                if (early != null && cont.isActive) cont.resume(early)
                else cont.invokeOnCancellation {
                    if (synchronized(lock) { pendingRpcs.remove(reqId) } != null) runCatching { bridge.cancelRpcRequest(reqId) }
                }
            }
        }
        if (awaited == null) {
            if (synchronized(lock) { pendingRpcs.remove(reqId) } != null) runCatching { bridge.cancelRpcRequest(reqId) }
            return CoreValueResult.Failure(timeoutMessage(canonicalMethod, timeoutMs), isUnavailable = true, errorCode = RPC_OUTCOME_UNKNOWN)
        }
        return awaited
    }

    /** Whether somebody waits for an answer of this computer, for example for the files it restores. */
    fun isWaiting(environmentId: String): Boolean = synchronized(lock) { pendingRpcs.values.any { it is PendingWaiter.Single && it.environmentId == environmentId } }

    fun failPendingRpcsForEnvironment(environmentId: String, message: String, isHostGone: Boolean = true) {
        if (isHostGone) clearHostGateFlags(environmentId)
        val (matching, cancelledIds) = synchronized(lock) {
            val toFail = LinkedHashSet<PendingWaiter>()
            val toCancel = ArrayList<String>()
            pendingRpcs.entries.iterator().let { it ->
                while (it.hasNext()) {
                    val e = it.next()
                    if (e.value.environmentId == environmentId) { toFail.add(e.value); toCancel.add(e.key); it.remove() }
                }
            }
            inFlightReads.entries.iterator().let { it ->
                while (it.hasNext()) {
                    val e = it.next()
                    if (e.value.environmentId == environmentId) { toFail.add(e.value); e.value.reqId?.let(toCancel::add); it.remove() }
                }
            }
            toFail.toList() to toCancel.distinct()
        }
        cancelledIds.forEach { runCatching { bridge.cancelRpcRequest(it) } }
        // These requests left the phone. Whether the computer still did them is not known.
        val failure = CoreValueResult.Failure(message, isUnavailable = true, errorCode = RPC_OUTCOME_UNKNOWN)
        matching.forEach { it.complete(failure) }
    }

    companion object {
        const val DEFAULT_RPC_TIMEOUT_MS: Long = 15_000L
        private const val MAX_EARLY_RPC_RESPONSES: Int = 128

        /** Restoring files can take a computer this long (goat2-client hostClient/threads.ts checkpointRequest). */
        private val SLOW_METHOD_TIMEOUT_MS = mapOf("rewind_branch" to 120_000L, "checkpoint_restore" to 120_000L, "checkpoint_redo" to 120_000L,
            // The computer gives a cloud provider 20 seconds.
            "cloud_agent" to 30_000L)

        /** The method name goes to the log only; the person reads [RpcUserCopy.noAnswer]. */
        private fun timeoutMessage(canonicalMethod: String, timeoutMs: Long): String {
            GoatCoreLog.w("rpc $canonicalMethod had no answer within ${timeoutMs}ms")
            return RpcUserCopy.noAnswer()
        }

        private fun notConfirmed(canonicalMethod: String): String {
            GoatCoreLog.w("rpc $canonicalMethod was not confirmed by the native client")
            return RpcUserCopy.notConfirmed()
        }

        private val BACKPRESSURE_TOKENS = arrayOf(
            "outbound queue full", "queue full", "queue_full", "backpressure",
            "too many pending", "max_pending", "pending_limit", "rate_limited", "subsystemfailed",
        )
        private val BACKPRESSURE_BY_LANG = mapOf(
            "ko" to "연결이 잠시 혼잡해요. 잠시 후 다시 시도해 주세요.",
            "ja" to "接続が一時的に混雑しています。少し待ってからもう一度お試しください。",
            "zh" to "连接暂时繁忙，请稍后再试。",
            "de" to "Die Verbindung ist gerade ausgelastet. Bitte versuche es gleich noch einmal.",
            "es" to "La conexión está ocupada en este momento. Inténtalo de nuevo en un momento.",
            "fr" to "La connexion est occupée pour le moment. Réessayez dans un instant.",
            "pt" to "A conexão está ocupada no momento. Tente novamente em instantes.",
            "ru" to "Соединение сейчас перегружено. Повторите попытку через мгновение.",
        )
        private val SEND_FAIL_BY_LANG = mapOf(
            "ko" to "호스트에 요청을 보내지 못했어요. 잠시 후 다시 시도해 주세요.",
            "ja" to "ホストへリクエストを送信できませんでした。もう一度お試しください。",
            "zh" to "无法向主机发送请求，请稍后再试。",
            "de" to "Anfrage an den Host konnte nicht gesendet werden. Bitte erneut versuchen.",
            "es" to "No se pudo enviar la solicitud al host. Inténtalo de nuevo.",
            "fr" to "Impossible d'envoyer la requête à l'hôte. Réessayez.",
            "pt" to "Não foi possível enviar a solicitação ao host. Tente novamente.",
            "ru" to "Не удалось отправить запрос на хост. Повторите попытку.",
        )

        internal fun localizedBackpressureMessage(locale: Locale = Locale.getDefault()): String =
            BACKPRESSURE_BY_LANG[locale.language.lowercase(Locale.US)]
                ?: "Connection is busy right now. Please try again in a moment."

        internal fun isBackpressureText(raw: String?): Boolean {
            if (raw.isNullOrBlank()) return false
            val lower = raw.lowercase(Locale.US)
            return BACKPRESSURE_TOKENS.any { lower.contains(it) }
        }

        private fun isRustBackpressureError(code: String?, message: String?): Boolean {
            val raw = Wave2DirectCorePlatformUniFfi.wireClassifyRpcErrorJson(
                JSONObject().put("rawMessage", message.orEmpty()).apply { if (!code.isNullOrBlank()) put("code", code) }.toString(),
            ) ?: return false
            val kind = runCatching { JSONObject(raw).optJSONObject("data")?.opt("kind") as? String }.getOrNull().orEmpty().lowercase(Locale.US)
            // Only match Rust `RpcErrorKind::OutboundQueueFull`; never mask host `usage_limit`/`quota_exceeded` (`rate_limited`).
            return kind == "outbound_queue_full"
        }

        /** [canonicalMethod] stays out of the text a person reads; the caller logs it with the error. */
        internal fun formatUserFacingRpcTransportError(
            error: Throwable, @Suppress("UNUSED_PARAMETER") canonicalMethod: String, locale: Locale = Locale.getDefault(),
        ): String {
            var cursor: Throwable? = error
            repeat(8) {
                val cur = cursor ?: return@repeat
                if (isBackpressureText(cur::class.java.name) || isBackpressureText(cur.message) || isRustBackpressureError(null, cur.message)) {
                    return localizedBackpressureMessage(locale)
                }
                cursor = cur.cause
            }
            return SEND_FAIL_BY_LANG[locale.language.lowercase(Locale.US)] ?: RpcUserCopy.SEND_FAILED_EN
        }

        internal fun formatUserFacingHostRejection(
            @Suppress("UNUSED_PARAMETER") method: String, errorCode: String?, errorMessage: String?, locale: Locale = Locale.getDefault(),
        ): String {
            if (isBackpressureText(errorCode) || isBackpressureText(errorMessage) || isRustBackpressureError(errorCode, errorMessage)) {
                return localizedBackpressureMessage(locale)
            }
            errorMessage?.trim()?.takeIf { it.isNotEmpty() }?.let { return it }
            // No method name or error code for the person ([method] and [errorCode] are logged by handleRpcResponse).
            return RpcUserCopy.refused(locale)
        }

        /** Not terminal_list: a list asked for after a close may not share the answer to one from before it. */
        private val SINGLE_FLIGHT_READ_METHODS: Set<String> = setOf(
            "read_page", "search_threads", "query_usage", "list_refs",
            "git_status", "git_diff", "git_log", "git_list_branches", "git_list_refs",
            "list_files", "read_file", "search_files", "diff_snapshot", "diff_file", "diff_review_comments",
            "pull_request_list", "pull_request_get", "pull_request_linked_threads",
            "memory_list_files", "memory_read_file", "get_machine_new_thread_options",
            "list_artifacts", "get_artifact", "read_artifact_text", "list_turn_artifacts",
            "list_notes", "read_note", "list_bots", "get_bot_roster",
            "list_scheduled_tasks", "list_routines", "list_automations",
        )

        internal fun isSingleFlightReadMethod(rawMethod: String, canonicalMethod: String): Boolean =
            rawMethod in SINGLE_FLIGHT_READ_METHODS || canonicalMethod in SINGLE_FLIGHT_READ_METHODS

        internal fun canonicalJsonString(obj: JSONObject): String = buildString(64) { appendCanonicalJson(this, obj) }

        private fun appendCanonicalJson(sb: StringBuilder, value: Any?) {
            when (value) {
                null, JSONObject.NULL -> sb.append("null")
                is JSONObject -> {
                    sb.append('{')
                    val keys = value.keys().asSequence().toMutableList().apply { sort() }
                    keys.forEachIndexed { i, k ->
                        if (i > 0) sb.append(',')
                        sb.append(JSONObject.quote(k)).append(':'); appendCanonicalJson(sb, value.opt(k))
                    }
                    sb.append('}')
                }
                is JSONArray -> {
                    sb.append('[')
                    for (i in 0 until value.length()) { if (i > 0) sb.append(','); appendCanonicalJson(sb, value.opt(i)) }
                    sb.append(']')
                }
                is String -> sb.append(JSONObject.quote(value))
                else -> sb.append(value.toString())
            }
        }
    }
}
