package si.goat.mobile.features.secrets

import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.platform.LocalContext
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import java.util.Locale
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.withTimeoutOrNull
import org.json.JSONObject
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.HostLiveFeatureFrameBus
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.storage.AndroidEncryptedSecretStore
import si.goat.mobile.core.transport.PersistedPairedHost
import si.goat.mobile.features.inbox.InboxRequestRef
import si.goat.mobile.features.inbox.InboxSecretProvider
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.threads.detail.ThreadPendingSecretRequest
import si.goat.mobile.features.threads.resolveLiveThreadRuntime

/** Which paired computers say `host_status.secretIntake`, so that the app asks them how an answer will travel. */
internal object SecretIntakeHosts {
    private const val STATUS_WAIT_MS = 3_000L

    private val advertised = MutableStateFlow<Map<String, Boolean>>(emptyMap())
    private val listener: (String, JSONObject) -> Unit = { environmentId, frame ->
        // A status about another machine says nothing about the computer that relayed it.
        if (frame.opt("type") == "host_status" && frame.isNull("machine")) {
            val offered = frame.opt("secretIntake").let { it == true || it is JSONObject }
            advertised.update { it + (environmentId to offered) }
        }
    }

    /** Call before the first connection. The bus keeps one copy of the same listener. */
    fun attach() {
        HostLiveFeatureFrameBus.register(listener)
        RemoteVaultHosts.attach()
    }

    /** Null when the computer has not said anything, which is not the same as an old host. */
    suspend fun advertises(rpc: LiveViewHostRpc?, host: String): Boolean? {
        advertised.value[host]?.let { return it }
        if (rpc == null) return null
        attach()
        val subId = rpc.subscribeLiveViewTopicWithId("secret-intake:$host", host, LiveGoatCoreClient.TOPIC_SUBSCRIBE_HOST_STATUS, null)
            ?: return null
        return try {
            withTimeoutOrNull(STATUS_WAIT_MS) { advertised.first { host in it } }?.get(host)
        } finally {
            rpc.unsubscribeLiveViewTopic(host, subId)
        }
    }

    internal fun clearForTests() {
        advertised.value = emptyMap()
    }
}

/** Connects the card of [request] to the computer that asked. Without a live connection the card says that it cannot check. */
@Composable
internal fun rememberSecretCardConnections(request: ThreadPendingSecretRequest, coreClient: GoatCoreClient?): SecretCardConnections {
    val appContext = LocalContext.current.applicationContext
    val facts by SecretRequestFactsStore.facts.collectAsStateWithLifecycle()
    val known = facts[request.requestId]
    val runtime = coreClient?.let(::resolveLiveThreadRuntime)
    val ref = remember(request.inboxItem) { request.inboxItem?.requestRef() }
    return remember(runtime, known, ref, request.environmentId, request.threadId, request.requestId, request.kind) {
        val context = known?.context ?: SecretVaultContext(factsLoaded = runtime == null)
        if (runtime == null) return@remember SecretCardConnections(context)
        val ids = HostScopedThreadId.parse(request.threadId, request.environmentId)
        SecretCardConnections(
            context = context,
            calls = liveSecretVaultCalls(runtime, ref?.threadId ?: ids.threadId, coreClient as? LiveViewHostRpc),
            hostTrust = runCatching { SecretHostTrust(AndroidEncryptedSecretStore.open(appContext)) }.getOrNull(),
            binding = SecretOfferBinding(
                threadId = ids.threadId,
                requestId = request.requestId,
                kind = if (context.oneTimeCode) "code" else request.kind.name.lowercase(Locale.ROOT),
                delivery = known?.delivery,
                origin = context.canonicalOrigin,
            ),
            remoteVault = liveRemoteVaultCalls(runtime, ref?.threadId ?: ids.threadId, coreClient as? LiveViewHostRpc),
            path = {
                val (transport, machine) = runtime.answerRoute(ref, ids.environmentId)
                secretAnswerPath(transport ?: ids.environmentId, machine, runtime.allHostsProvider())
            },
        )
    }
}

/** The 1Password sources the thread's computer has set up, for a key that is added to a message. */
@Composable
internal fun rememberSecretProviders(coreClient: GoatCoreClient, environmentId: String): List<InboxSecretProvider> {
    val settings = resolveLiveThreadRuntime(coreClient)?.frames?.hostSettingsFor(environmentId)
    return remember(settings) { onePasswordProviders(settings) }
}

/** Same rule as the providers of a request card (`LiveInboxAndThreadsActions.extractOnePasswordSecretProviders`). */
internal fun onePasswordProviders(settings: JSONObject?): List<InboxSecretProvider> {
    val all = settings?.optJSONObject("secretProviders") ?: return emptyList()
    return all.keys().asSequence().filter { it.isNotBlank() }.mapNotNull { id ->
        val entry = all.optJSONObject(id)?.takeIf { it.optString("kind").equals("one_password", ignoreCase = true) } ?: return@mapNotNull null
        InboxSecretProvider(id.trim(), displayLabel(entry.opt("label") as? String) ?: id.trim())
    }.toList()
}

/**
 * The way an answer to this request takes, found the same way as in LiveInboxAndThreadsActions.resolveRefTransportAndMachine: with
 * several hubs in front of one computer, the check has to go through the hub that will carry the answer.
 */
private fun LiveGoatCoreClientRuntime.answerRoute(ref: InboxRequestRef?, environmentId: String): Pair<String?, JSONObject?> {
    if (ref == null) return resolveTransportAndMachine(environmentId)
    val meta = inboxResolutionMeta(ref.itemId) ?: inboxResolutionMeta(ref.requestId)
    return resolveTransportAndMachine(
        targetEnvironmentId = meta?.environmentId?.ifBlank { null } ?: ref.environmentId.ifBlank { null },
        remoteMachineNodeId = meta?.remoteMachineNodeId ?: ref.machineId.takeIf { it.isNotBlank() && it != ref.environmentId },
        remoteMachineName = meta?.remoteMachineName,
        wireRemoteMachineNodeId = meta?.wireRemoteMachineNodeId,
    )
}

/** [machine] is only used to look a computer up in [paired]. What a hub says about it is never taken over. */
internal fun secretAnswerPath(transport: String?, machine: JSONObject?, paired: List<PersistedPairedHost>): SecretAnswerPath {
    fun known(id: String?) = id?.takeIf { it.isNotBlank() }?.let { wanted ->
        paired.firstOrNull { it.environmentId == wanted } ?: paired.firstOrNull { it.nodeId == wanted }
    }
    val carrier = known(transport)
    val target = if (machine == null) carrier else known(machine.opt("nodeId") as? String)
    return SecretAnswerPath(
        hub = if (machine == null) null else SecretHub(transport.orEmpty(), displayLabel(carrier?.label)),
        target = target?.takeIf { it.nodeId.isNotBlank() }?.let { SecretPairedHost(it.nodeId, displayLabel(it.label)) },
        transport = transport,
        machine = machine?.toString(),
    )
}
