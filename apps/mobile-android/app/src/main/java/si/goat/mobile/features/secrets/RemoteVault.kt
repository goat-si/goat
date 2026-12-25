package si.goat.mobile.features.secrets

import java.util.UUID
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.rpc.HostLiveFeatureFrameBus
import si.goat.mobile.core.rpc.RPC_OUTCOME_UNKNOWN
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.inbox.InboxSecretKind

/** A Vault item on another machine that fits a pending request. A name and a place, never a value. */
data class RemoteVaultItem(val id: String, val label: String, val origin: String, val hostId: String, val hostName: String)

private val ITEM_FIELDS =
    setOf("itemId", "label", "canonicalOrigin", "kind", "hostId", "hostName", "updatedAt", "allowCrossMachineAutoTransfer")
private const val MAX_ITEMS = 16

/** The items for exactly this site. One that carries anything else is dropped. */
internal fun parseRemoteVaultItems(root: JSONObject?, origin: String): List<RemoteVaultItem> {
    val reply = root?.optJSONObject("remoteVault") ?: root?.optJSONObject("value")?.optJSONObject("remoteVault")
    val items = reply?.optJSONArray("items") ?: JSONArray()
    return (0 until minOf(items.length(), MAX_ITEMS)).mapNotNull { index ->
        val item = items.optJSONObject(index) ?: return@mapNotNull null
        fun text(key: String) = (item.opt(key) as? String)?.takeIf { it.isNotBlank() }
        if (item.keys().asSequence().any { it !in ITEM_FIELDS } || item.opt("kind") != "secret" || text("canonicalOrigin") != origin) {
            return@mapNotNull null
        }
        RemoteVaultItem(
            id = text("itemId") ?: return@mapNotNull null,
            label = text("label") ?: return@mapNotNull null,
            origin = origin,
            hostId = text("hostId") ?: return@mapNotNull null,
            hostName = text("hostName") ?: return@mapNotNull null,
        )
    }
}

/** A code changes every time, a card is never in the Vault, and a file has no site to match. */
internal fun mayUseRemoteVault(kind: InboxSecretKind, oneTimeCode: Boolean, delivery: String?, origin: String?): Boolean =
    (kind == InboxSecretKind.SECRET || kind == InboxSecretKind.LOGIN) && !oneTimeCode && delivery != "file" && origin != null

/** An item is one value without a user name, so it would fill only half of a login. */
internal fun maySendRemoteVaultItem(kind: InboxSecretKind): Boolean = kind == InboxSecretKind.SECRET

enum class RemoteVaultAction { RUN_THERE, SEND_ONCE }

/** Why it did not happen. Only [UNKNOWN] leaves open whether the item was sent. */
enum class RemoteVaultFailure {
    APPROVE_THERE, ITEM_CHANGED, REQUEST_CLOSED, OUTDATED, UNKNOWN, FAILED;

    companion object {
        fun of(reason: String?): RemoteVaultFailure = when (reason) {
            "approve_on_vault_host" -> APPROVE_THERE
            "vault_item_changed", "vault_item_unusable" -> ITEM_CHANGED
            "secret_request_changed", "secret_request_not_open", "secret_request_closed", "already_answered" -> REQUEST_CLOSED
            "remote_outdated" -> OUTDATED
            // The host says "unknown_outcome". This phone says RPC_OUTCOME_UNKNOWN when no answer came in time.
            null, RPC_OUTCOME_UNKNOWN, "unknown_outcome" -> UNKNOWN
            else -> FAILED
        }
    }
}

/** The connected computer passes a call on to the thread's one or, when the item is in its own Vault, sends the item itself. */
interface RemoteVaultCalls {
    /** Empty when no machine has one, and when the host is too old to ask. */
    suspend fun locate(path: SecretAnswerPath, requestId: String, origin: String): List<RemoteVaultItem>

    /** Null when it worked. */
    suspend fun use(path: SecretAnswerPath, requestId: String, item: RemoteVaultItem, action: RemoteVaultAction): RemoteVaultFailure?
}

internal class LiveRemoteVaultCalls(
    /** Connection, method, parameters and client request id. */
    private val call: suspend (String, String, JSONObject, String) -> CoreValueResult<String>,
    private val threadId: String,
    private val supported: suspend (String) -> Boolean,
) : RemoteVaultCalls {
    override suspend fun locate(path: SecretAnswerPath, requestId: String, origin: String): List<RemoteVaultItem> = try {
        val result = send(path, requestId, JSONObject().put("type", "locate"))
        parseRemoteVaultItems((result as? CoreValueResult.Success)?.value?.let(::JSONObject), origin)
    } catch (e: CancellationException) { throw e } catch (_: Exception) { emptyList() }

    override suspend fun use(
        path: SecretAnswerPath,
        requestId: String,
        item: RemoteVaultItem,
        action: RemoteVaultAction,
    ): RemoteVaultFailure? = try {
        val frame = JSONObject()
            .put("vaultHost", JSONObject().put("nodeId", item.hostId).put("name", item.hostName))
            .put("itemId", item.id)
        when (action) {
            RemoteVaultAction.RUN_THERE -> frame.put("type", "run_there")
            RemoteVaultAction.SEND_ONCE -> frame.put("type", "transfer_once").put("canonicalOrigin", item.origin)
        }
        when (val result = send(path, requestId, frame)) {
            null -> RemoteVaultFailure.OUTDATED
            is CoreValueResult.Success -> null
            is CoreValueResult.Failure -> RemoteVaultFailure.of(result.errorCode)
        }
    } catch (e: CancellationException) { throw e } catch (_: Exception) { RemoteVaultFailure.UNKNOWN }

    /** Null when nothing went out: there is no connection, or the host does not take the command. */
    private suspend fun send(path: SecretAnswerPath, requestId: String, action: JSONObject): CoreValueResult<String>? {
        val transport = path.transport?.takeIf { it.isNotBlank() && supported(it) } ?: return null
        val params = JSONObject().put("threadId", threadId).put("requestId", requestId).put("action", action)
        path.machine?.let { params.put("machine", JSONObject(it)) }
        return call(transport, "remote_vault", params, "crq-${UUID.randomUUID()}")
    }
}

/** Which computers say host_status.remoteVault. [SecretIntakeHosts] attaches it and asks for the status. */
internal object RemoteVaultHosts {
    private val supported = MutableStateFlow<Set<String>>(emptySet())
    private val listener: (String, JSONObject) -> Unit = { environmentId, frame -> record(environmentId, frame) }

    fun attach() {
        HostLiveFeatureFrameBus.register(listener)
    }

    fun record(environmentId: String, frame: JSONObject) {
        // A status about another machine says nothing about the computer that relayed it.
        if (frame.opt("type") != "host_status" || !frame.isNull("machine")) return
        supported.update { if (frame.opt("remoteVault") == true) it + environmentId else it - environmentId }
    }

    fun supports(environmentId: String): Boolean = environmentId in supported.value
}
