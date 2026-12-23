package si.goat.mobile.features.settings.secretproviders

import java.util.UUID
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import org.json.JSONObject
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.secrets.HostSecretFeature
import si.goat.mobile.features.secrets.SecretIntakeHosts
import si.goat.mobile.features.threads.resolveLiveThreadRuntime

sealed interface ProvidersAnswer {
    data class Ok(val reply: SecretProvidersReply) : ProvidersAnswer
    data class Failed(val problem: ProvidersProblem) : ProvidersAnswer
}

/** One computer's 1Password accounts. */
interface SecretProvidersClient {
    suspend fun list(): ProvidersAnswer
    suspend fun set(account: OnePasswordAccount, revision: String): ProvidersAnswer

    /** An account in use comes back in the list, with the places, until [inUseConfirmed]. */
    suspend fun remove(id: String, revision: String, inUseConfirmed: Boolean): ProvidersAnswer
    suspend fun test(id: String): ProvidersAnswer
    suspend fun whereUsed(id: String): ProvidersAnswer
}

internal class LiveSecretProvidersClient(
    private val environmentId: String,
    /** The connection and the machine value for this computer, or null without a connection. */
    private val route: () -> Pair<String, JSONObject?>?,
    /** Null while the computer on the connection has not said whether it takes part. */
    private val advertised: suspend (String) -> Boolean?,
    private val call: suspend (transport: String, params: JSONObject, clientRequestId: String, timeoutMs: Long) -> CoreValueResult<String>,
) : SecretProvidersClient {
    override suspend fun list() = request(op("list"))
    override suspend fun set(account: OnePasswordAccount, revision: String) =
        request(op("set").put("account", account.toJson()).put("revision", revision))
    override suspend fun remove(id: String, revision: String, inUseConfirmed: Boolean) =
        request(op("remove").put("id", id).put("revision", revision).put("inUseConfirmed", inUseConfirmed))
    override suspend fun test(id: String) = request(op("test").put("id", id), TEST_TIMEOUT_MS)
    override suspend fun whereUsed(id: String) = request(op("where_used").put("id", id))

    private fun op(name: String) = JSONObject().put("op", name)

    private suspend fun request(request: JSONObject, timeoutMs: Long = CALL_TIMEOUT_MS): ProvidersAnswer = try {
        ask(request, timeoutMs)
    } catch (error: CancellationException) {
        throw error
    } catch (_: Exception) {
        ProvidersAnswer.Failed(ProvidersProblem.FAILED)
    }

    private suspend fun ask(request: JSONObject, timeoutMs: Long): ProvidersAnswer {
        val (transport, machine) = route() ?: return ProvidersAnswer.Failed(ProvidersProblem.OFFLINE)
        when (advertised(transport)) {
            true -> Unit
            false -> return ProvidersAnswer.Failed(ProvidersProblem.NOT_SUPPORTED)
            null -> return ProvidersAnswer.Failed(ProvidersProblem.OFFLINE)
        }
        val params = JSONObject().put("request", request)
        machine?.let { params.put("machine", it) }
        return when (val result = call(transport, params, "crq-" + UUID.randomUUID(), timeoutMs)) {
            is CoreValueResult.Success -> {
                val root = JSONObject(result.value)
                val reply = parseSecretProvidersReply(root.optJSONObject("secretProviders") ?: root.optJSONObject("value")?.optJSONObject("secretProviders"))
                if (reply == null) ProvidersAnswer.Failed(ProvidersProblem.FAILED) else {
                    OnePasswordAccounts.remember(environmentId, reply.accounts)
                    ProvidersAnswer.Ok(reply)
                }
            }
            is CoreValueResult.Failure -> ProvidersAnswer.Failed(problemOf(result))
        }
    }

    /** The app gets a refusal's code and not its reason. */
    private fun problemOf(failure: CoreValueResult.Failure) = when (failure.errorCode) {
        "conflict", "not_found" -> ProvidersProblem.CHANGED
        "permission_denied" -> ProvidersProblem.NOT_ALLOWED
        "invalid_request" -> ProvidersProblem.NOT_ACCEPTED
        "remote_unsupported", "unknown_remote_method", "remote_outdated", "unsupported" -> ProvidersProblem.NOT_SUPPORTED
        "unavailable" -> ProvidersProblem.DAMAGED_FILE
        // Also a call that left and got no answer in time.
        else -> if (failure.isUnavailable) ProvidersProblem.OFFLINE else ProvidersProblem.FAILED
    }

    private companion object {
        const val CALL_TIMEOUT_MS = 15_000L

        /** The computer gives 1Password 25 seconds, because a person may have to unlock it there. */
        const val TEST_TIMEOUT_MS = 60_000L
    }
}

/** The accounts of each computer as they were read last, for the places that offer them as a source. Names only. */
object OnePasswordAccounts {
    private val known = MutableStateFlow<Map<String, List<OnePasswordAccount>>>(emptyMap())
    val byEnvironment: StateFlow<Map<String, List<OnePasswordAccount>>> = known.asStateFlow()

    fun of(environmentId: String): List<OnePasswordAccount> = known.value[environmentId].orEmpty()

    internal fun remember(environmentId: String, accounts: List<OnePasswordAccount>) =
        known.update { if (it[environmentId] == accounts) it else it + (environmentId to accounts) }

    internal fun clearForTests() { known.value = emptyMap() }
}

internal fun liveSecretProvidersClient(coreClient: GoatCoreClient, environmentId: String): SecretProvidersClient? {
    val runtime = resolveLiveThreadRuntime(coreClient) ?: return null
    return LiveSecretProvidersClient(
        environmentId = environmentId,
        route = { runtime.providersRoute(environmentId) },
        advertised = { SecretIntakeHosts.advertises(coreClient as? LiveViewHostRpc, it, HostSecretFeature.PROVIDERS) },
        call = { transport, params, id, timeoutMs -> runtime.rpc.performCanonicalRpc(transport, "secret_providers", params, id, timeoutMs) },
    )
}

/** Whether the computer on the connection manages 1Password accounts. A computer behind it may still answer that it cannot. */
internal suspend fun offersSecretProviders(coreClient: GoatCoreClient, environmentId: String): Boolean {
    val (transport, _) = resolveLiveThreadRuntime(coreClient)?.providersRoute(environmentId) ?: return false
    return SecretIntakeHosts.advertises(coreClient as? LiveViewHostRpc, transport, HostSecretFeature.PROVIDERS) == true
}

private fun LiveGoatCoreClientRuntime.providersRoute(environmentId: String): Pair<String, JSONObject?>? {
    val (transport, machine) = resolveTransportAndMachine(environmentId)
    return transport?.takeIf { it.isNotBlank() && isConnected(it) }?.let { it to machine }
}
