package si.goat.mobile.features.secrets

import java.util.UUID
import kotlinx.coroutines.delay
import org.json.JSONObject
import si.goat.mobile.core.auth.LiveQrApprovalCalls
import si.goat.mobile.core.ffi.MachineKeys
import si.goat.mobile.core.ffi.SecretSealBridge
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.transport.MachinePinStore
import si.goat.mobile.core.transport.PersistedPairedHost
import si.goat.mobile.core.transport.machineKeys
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.library.projects.BindApprovalKeyRequest
import si.goat.mobile.features.library.projects.PhoneApprovalContext

/** What this phone's own records say about the computer at the far end of a way. */
internal class LiveMachineChecks(
    private val paired: () -> List<PersistedPairedHost>,
    private val pins: MachinePinStore,
    private val seal: SecretSealBridge,
    private val calls: MachineCheckCalls,
    private val takesPart: (environmentId: String) -> Boolean,
) : MachineChecks {
    override fun isOffered(path: SecretAnswerPath): Boolean = target(path)?.let { takesPart(it.environmentId) } == true

    override fun isConfirmed(path: SecretAnswerPath): Boolean {
        if (path.hub != null) return false
        return target(path)?.let { pins.validFor(it, hub = null, seal) } != null
    }

    override fun session(path: SecretAnswerPath): MachineCheckSession? {
        val target = target(path) ?: return null
        val name = paired().firstOrNull { it.environmentId == target.environmentId }?.label
        return MachineCheckSession(displayLabel(name) ?: target.environmentId, target, calls, seal, pins)
    }

    private fun target(path: SecretAnswerPath): MachineKeys? {
        val route = path.sealing
        if (route != null) return route.target?.takeIf { it.environmentId != route.hub.environmentId && it.nodeId != route.hub.nodeId }
        return if (path.hub == null) paired().firstOrNull { it.environmentId == path.transport }?.machineKeys else null
    }
}

internal class LiveMachineCheckCalls(
    private val runtime: LiveGoatCoreClientRuntime,
    private val reconnect: suspend (environmentId: String) -> Unit,
) : MachineCheckCalls {
    override suspend fun connect(environmentId: String): SessionKeys? {
        keys(environmentId)?.let { return it }
        reconnect(environmentId)
        repeat((CONNECT_WAIT_MS / CONNECT_POLL_MS).toInt()) {
            keys(environmentId)?.let { return it }
            delay(CONNECT_POLL_MS)
        }
        return keys(environmentId)
    }

    private fun keys(environmentId: String) = runtime.keysOfOpenSocket(environmentId)?.let { SessionKeys(it.machineNoisePubB64, it.phoneNoisePubB64) }

    override suspend fun send(environmentId: String, request: JSONObject): MachineCheckAnswer {
        // Another connection must never answer for this computer.
        if (keys(environmentId) == null) return MachineCheckAnswer.Unreachable
        val params = JSONObject().put("request", request)
        return when (val result = runtime.performCanonicalRpc(environmentId, "machine_check", params, "crq-" + UUID.randomUUID())) {
            is CoreValueResult.Failure -> if (result.isUnavailable) MachineCheckAnswer.Unreachable else MachineCheckAnswer.Refused(result.errorCode)
            is CoreValueResult.Success -> commandValue(result.value, "machineCheck")?.let(MachineCheckAnswer::Reply) ?: MachineCheckAnswer.Refused(null)
        }
    }

    private companion object {
        const val CONNECT_WAIT_MS = 15_000L
        const val CONNECT_POLL_MS = 250L
    }
}

internal class LiveSealingSetupCalls(private val client: GoatCoreClient) : SealingSetupCalls {
    override suspend fun phoneContext(hubEnvironmentId: String): PhoneApprovalContext? =
        (client.resolvePhoneApprovalContext(hubEnvironmentId) as? CoreValueResult.Success)?.value

    override suspend fun bind(hubEnvironmentId: String, request: BindApprovalKeyRequest): KeyBindAnswer =
        when (val result = client.requestApprovalKeyBinding(hubEnvironmentId, request)) {
            is CoreValueResult.Success -> if (result.value.alreadyBoundSameKey) KeyBindAnswer.SameKey else KeyBindAnswer.Waits
            is CoreValueResult.Failure -> {
                val code = result.errorCode
                when {
                    result.isUnavailable -> KeyBindAnswer.Unreachable
                    code?.startsWith(LiveQrApprovalCalls.PAIRING_GEN_MISMATCH) == true ->
                        KeyBindAnswer.Refused(LiveQrApprovalCalls.PAIRING_GEN_MISMATCH, code.substringAfter(':', "").toLongOrNull())
                    else -> KeyBindAnswer.Refused(code, null)
                }
            }
        }
}

/** Sends one envelope over the checked way. It never looks for another way and never sends twice. */
internal class LiveEnvelopeDelivery(
    private val threadId: String,
    private val isConnected: (transport: String) -> Boolean,
    private val call: suspend (transport: String, params: JSONObject, clientRequestId: String) -> CoreValueResult<String>,
) {
    suspend fun send(path: SecretAnswerPath, requestId: String, envelope: JSONObject): SealedSendResult {
        val transport = path.transport?.takeIf { it.isNotBlank() && isConnected(it) }
            ?: return SealedSendResult.NotSent(SealedSendResult.Reason.NOT_CONNECTED)
        val params = JSONObject().put("threadId", threadId).put("requestId", requestId).put("envelope", envelope)
        path.machine?.let { params.put("machine", JSONObject(it)) }
        return when (val result = call(transport, params, "crq-" + UUID.randomUUID())) {
            is CoreValueResult.Success -> {
                val isAccepted = commandValue(result.value, "secretReceipt")?.opt("outcome") == "accepted"
                if (isAccepted) SealedSendResult.Sent else SealedSendResult.Unclear
            }
            // A hub that lost the target also refuses, and then nobody knows whether the envelope arrived.
            is CoreValueResult.Failure ->
                if (!result.isUnavailable && result.errorCode in refusals) SealedSendResult.NotSent(SealedSendResult.Reason.REFUSED) else SealedSendResult.Unclear
        }
    }

    private companion object {
        /** Codes that only the target or the hub gives before anything is stored. */
        val refusals = setOf("conflict", "failed_precondition", "permission_denied", "invalid_request", "resource_exhausted")
    }
}

/** One field of a command result, which arrives bare or inside "value". */
internal fun commandValue(result: String, field: String): JSONObject? {
    val root = runCatching { JSONObject(result) }.getOrNull() ?: return null
    return root.optJSONObject(field) ?: root.optJSONObject("value")?.optJSONObject(field)
}
