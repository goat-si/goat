package si.goat.mobile.features.secrets

import java.util.UUID
import kotlinx.coroutines.CancellationException
import org.json.JSONObject
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc

interface SecretVaultCalls {
    suspend fun openIntake(requestId: String): SecretIntakeResult
    suspend fun saveSecret(name: String, value: String, domain: String?, clientRequestId: String): SecretSaveResult
}

sealed interface SecretSaveResult {
    data class Saved(val id: String) : SecretSaveResult
    data object Refused : SecretSaveResult
    data object Failed : SecretSaveResult
}

internal class LiveSecretVaultCalls(
    private val call: suspend (String, JSONObject, String) -> CoreValueResult<String>,
    private val threadId: String,
    /** Set when a hub passes the call on. Read for every call, because a phone can switch between a hub and a direct connection. */
    private val machine: () -> JSONObject?,
    /** Null while the host has not said whether it takes part. */
    private val intakeAdvertised: suspend () -> Boolean?,
) : SecretVaultCalls {
    override suspend fun openIntake(requestId: String): SecretIntakeResult {
        return try {
            when (intakeAdvertised()) {
                true -> Unit
                false -> return SecretIntakeResult.Unsupported
                null -> return SecretIntakeResult.Failed
            }
            val params = JSONObject().put("threadId", threadId).put("requestId", requestId).withMachine()
            val result = call("open_secret_intake", params, "crq-${UUID.randomUUID()}")
            val root = (result as? CoreValueResult.Success)?.value?.let(::JSONObject)
            val intake = root?.optJSONObject("secretIntake") ?: root?.optJSONObject("value")?.optJSONObject("secretIntake")
            intake?.let(::parseSecretIntake) ?: SecretIntakeResult.Failed
        } catch (e: CancellationException) { throw e } catch (_: Exception) { SecretIntakeResult.Failed }
    }

    override suspend fun saveSecret(name: String, value: String, domain: String?, clientRequestId: String): SecretSaveResult = try {
        val params = JSONObject().put("name", name).put("scope", "global").put("value", value).withMachine()
        if (domain != null) params.put("domain", domain)
        when (val result = call("create_secret", params, clientRequestId)) {
            is CoreValueResult.Failure -> if (result.errorCode in setOf("permission_denied", "not_authorized")) SecretSaveResult.Refused else SecretSaveResult.Failed
            is CoreValueResult.Success -> {
                val root = JSONObject(result.value)
                val secret = root.optJSONObject("secret") ?: root.optJSONObject("value")?.optJSONObject("secret")
                val id = (secret?.opt("id") as? String)?.takeIf { it.isNotBlank() }
                if (id == null) SecretSaveResult.Failed else SecretSaveResult.Saved(id)
            }
        }
    } catch (e: CancellationException) { throw e } catch (_: Exception) { SecretSaveResult.Failed }

    private fun JSONObject.withMachine(): JSONObject = apply { machine()?.let { put("machine", it) } }
}

internal fun liveSecretVaultCalls(
    runtime: LiveGoatCoreClientRuntime,
    environmentId: String,
    threadId: String,
    statusRpc: LiveViewHostRpc?,
): SecretVaultCalls {
    fun route() = runtime.resolveTransportAndMachine(environmentId)
    return LiveSecretVaultCalls(
        call = { method, params, id -> runtime.performCanonicalRpc(route().first ?: environmentId, method, params, id) },
        threadId = threadId,
        machine = { route().second },
        intakeAdvertised = { SecretIntakeHosts.advertises(statusRpc, route().first ?: environmentId) },
    )
}
