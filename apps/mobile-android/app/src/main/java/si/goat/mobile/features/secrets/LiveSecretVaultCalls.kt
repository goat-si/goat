package si.goat.mobile.features.secrets

import java.util.UUID
import kotlinx.coroutines.CancellationException
import org.json.JSONObject
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.inbox.InboxSecretReply
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.threads.detail.encodeSecretAnswerJson

/** Every call takes the way that was checked and never looks for another one. Without that connection it fails. */
interface SecretVaultCalls {
    suspend fun openIntake(path: SecretAnswerPath, requestId: String): SecretIntakeResult
    suspend fun answer(path: SecretAnswerPath, requestId: String, reply: InboxSecretReply): CoreActionResult
    suspend fun saveSecret(path: SecretAnswerPath, name: String, value: String, domain: String?, clientRequestId: String): SecretSaveResult
}

sealed interface SecretSaveResult {
    data class Saved(val id: String) : SecretSaveResult
    data object Refused : SecretSaveResult
    data object Failed : SecretSaveResult
}

internal class LiveSecretVaultCalls(
    /** Connection, method, parameters and client request id. */
    private val call: suspend (String, String, JSONObject, String) -> CoreValueResult<String>,
    private val threadId: String,
    /** Null while the host has not said whether it takes part. */
    private val intakeAdvertised: suspend (String) -> Boolean?,
) : SecretVaultCalls {
    override suspend fun openIntake(path: SecretAnswerPath, requestId: String): SecretIntakeResult {
        val transport = path.connection ?: return SecretIntakeResult.Failed
        return try {
            when (intakeAdvertised(transport)) {
                true -> Unit
                false -> return SecretIntakeResult.Unsupported
                null -> return SecretIntakeResult.Failed
            }
            val params = JSONObject().put("threadId", threadId).put("requestId", requestId).withMachine(path)
            val result = call(transport, "open_secret_intake", params, "crq-${UUID.randomUUID()}")
            val root = (result as? CoreValueResult.Success)?.value?.let(::JSONObject)
            val intake = root?.optJSONObject("secretIntake") ?: root?.optJSONObject("value")?.optJSONObject("secretIntake")
            intake?.let(::parseSecretIntake) ?: SecretIntakeResult.Failed
        } catch (e: CancellationException) { throw e } catch (_: Exception) { SecretIntakeResult.Failed }
    }

    override suspend fun answer(path: SecretAnswerPath, requestId: String, reply: InboxSecretReply): CoreActionResult {
        val transport = path.connection ?: return CoreActionResult.Unavailable("Host is not connected.")
        val params = JSONObject().put("threadId", threadId).put("requestId", requestId).put("answer", encodeSecretAnswerJson(reply)).withMachine(path)
        return when (val result = call(transport, "answer_secret_request", params, "crq-${UUID.randomUUID()}")) {
            is CoreValueResult.Success -> CoreActionResult.Accepted
            is CoreValueResult.Failure ->
                if (result.isUnavailable) CoreActionResult.Unavailable(result.message) else CoreActionResult.Rejected(result.message, reason = result.errorCode)
        }
    }

    override suspend fun saveSecret(path: SecretAnswerPath, name: String, value: String, domain: String?, clientRequestId: String): SecretSaveResult = try {
        val params = JSONObject().put("name", name).put("scope", "global").put("value", value).withMachine(path)
        if (domain != null) params.put("domain", domain)
        when (val result = path.connection?.let { call(it, "create_secret", params, clientRequestId) }) {
            null -> SecretSaveResult.Failed
            is CoreValueResult.Failure -> if (result.errorCode in setOf("permission_denied", "not_authorized")) SecretSaveResult.Refused else SecretSaveResult.Failed
            is CoreValueResult.Success -> {
                val root = JSONObject(result.value)
                val secret = root.optJSONObject("secret") ?: root.optJSONObject("value")?.optJSONObject("secret")
                val id = (secret?.opt("id") as? String)?.takeIf { it.isNotBlank() }
                if (id == null) SecretSaveResult.Failed else SecretSaveResult.Saved(id)
            }
        }
    } catch (e: CancellationException) { throw e } catch (_: Exception) { SecretSaveResult.Failed }

    /** A blank id would let the call go out on whatever connection is active. */
    private val SecretAnswerPath.connection: String? get() = transport?.takeIf { it.isNotBlank() }

    private fun JSONObject.withMachine(path: SecretAnswerPath): JSONObject = apply { path.machine?.let { put("machine", JSONObject(it)) } }
}

internal fun liveSecretVaultCalls(
    runtime: LiveGoatCoreClientRuntime,
    threadId: String,
    statusRpc: LiveViewHostRpc?,
): SecretVaultCalls {
    return LiveSecretVaultCalls(
        call = { transport, method, params, id -> runtime.performCanonicalRpc(transport, method, params, id) },
        threadId = threadId,
        intakeAdvertised = { transport -> SecretIntakeHosts.advertises(statusRpc, transport) },
    )
}

internal fun liveRemoteVaultCalls(runtime: LiveGoatCoreClientRuntime, threadId: String, statusRpc: LiveViewHostRpc?): RemoteVaultCalls =
    LiveRemoteVaultCalls(
        call = { transport, method, params, id -> runtime.performCanonicalRpc(transport, method, params, id) },
        threadId = threadId,
        // The same status frame carries both flags, so waiting for the first one is enough.
        supported = { transport -> SecretIntakeHosts.advertises(statusRpc, transport) != null && RemoteVaultHosts.supports(transport) },
    )
