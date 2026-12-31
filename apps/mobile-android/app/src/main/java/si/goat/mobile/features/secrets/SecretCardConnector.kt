package si.goat.mobile.features.secrets

import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.platform.LocalContext
import androidx.fragment.app.FragmentActivity
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import java.util.Locale
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.withTimeoutOrNull
import org.json.JSONObject
import si.goat.mobile.core.ffi.DirectSecretSealUniFfi
import si.goat.mobile.core.ffi.InboxRef
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.HostLiveFeatureFrameBus
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.storage.AndroidBiometricApprovalAuthorizer
import si.goat.mobile.core.storage.AndroidEncryptedSecretStore
import si.goat.mobile.core.transport.MachinePinStore
import si.goat.mobile.core.transport.PersistedPairedHost
import si.goat.mobile.core.transport.machineKeys
import si.goat.mobile.features.inbox.InboxRequestRef
import si.goat.mobile.features.inbox.InboxSecretProvider
import si.goat.mobile.features.library.projects.signing.AndroidBiometricApprovalSigner
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.pairing.pairing.ConnectHubIntent
import si.goat.mobile.features.settings.SettingsSuiteRoutes
import si.goat.mobile.features.settings.SettingsTarget
import si.goat.mobile.features.settings.secretproviders.OnePasswordAccount
import si.goat.mobile.features.settings.secretproviders.OnePasswordAccounts
import si.goat.mobile.features.settings.secretproviders.liveSecretProvidersClient
import si.goat.mobile.features.threads.attach.findActivityOrNull
import si.goat.mobile.features.threads.detail.ThreadPendingSecretRequest
import si.goat.mobile.features.threads.resolveLiveThreadRuntime
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.LocalGoatNavigator

/** What a computer's own status says about secrets. */
internal enum class HostSecretFeature(val wire: String) {
    /** It takes sealed answers and says how an answer will travel. */
    INTAKE("secretIntake"),
    MACHINE_CHECK("machineCheck"),
    PROVIDERS("secretProviders"),
}

/** Which paired computers take part in which of the [HostSecretFeature]s. */
internal object SecretIntakeHosts {
    private const val STATUS_WAIT_MS = 3_000L

    private val advertised = MutableStateFlow<Map<String, Set<HostSecretFeature>>>(emptyMap())
    private val listener: (String, JSONObject) -> Unit = { environmentId, frame ->
        // A status about another machine says nothing about the computer that relayed it.
        if (frame.opt("type") == "host_status" && frame.isNull("machine")) {
            val offered = HostSecretFeature.entries.filterTo(HashSet()) { feature -> frame.opt(feature.wire).let { it == true || it is JSONObject } }
            advertised.update { it + (environmentId to offered) }
        }
    }

    /** Call before the first connection. The bus keeps one copy of the same listener. */
    fun attach() {
        HostLiveFeatureFrameBus.register(listener)
        RemoteVaultHosts.attach()
    }

    /** Null when the computer has not said anything, which is not the same as an old host. */
    suspend fun advertises(rpc: LiveViewHostRpc?, host: String, feature: HostSecretFeature = HostSecretFeature.INTAKE): Boolean? =
        featuresOf(rpc, host)?.let { feature in it }

    /** What the computer said last, without asking it. */
    fun hasSaid(host: String, feature: HostSecretFeature): Boolean = advertised.value[host]?.contains(feature) == true

    private suspend fun featuresOf(rpc: LiveViewHostRpc?, host: String): Set<HostSecretFeature>? {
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
    val context = LocalContext.current
    val appContext = context.applicationContext
    val navigator = LocalGoatNavigator.current
    val facts by SecretRequestFactsStore.facts.collectAsStateWithLifecycle()
    val known = facts[request.requestId]
    val runtime = coreClient?.let(::resolveLiveThreadRuntime)
    val ref = remember(request.inboxItem) { request.inboxItem?.requestRef() }
    return remember(runtime, known, ref, request.environmentId, request.threadId, request.requestId, request.kind) {
        val facts = known?.context ?: SecretVaultContext(factsLoaded = runtime == null)
        if (runtime == null) return@remember SecretCardConnections(facts)
        val ids = HostScopedThreadId.parse(request.threadId, request.environmentId)
        val threadId = ref?.threadId ?: ids.threadId
        val store = runCatching { AndroidEncryptedSecretStore.open(appContext) }.getOrNull()
        val pins = store?.let(::MachinePinStore)
        val seal = DirectSecretSealUniFfi
        val signer = AndroidBiometricApprovalSigner(context)
        val personCheck = (context.findActivityOrNull() as? FragmentActivity)?.let(::AndroidBiometricApprovalAuthorizer)
        val delivery = LiveEnvelopeDelivery(threadId, runtime::isDirectlyConnected) { transport, params, id ->
            runtime.performCanonicalRpc(transport, "answer_secret_envelope", params, id)
        }
        SecretCardConnections(
            context = facts,
            calls = liveSecretVaultCalls(runtime, threadId, coreClient as? LiveViewHostRpc),
            hostTrust = store?.let(::SecretHostTrust),
            envelopeSender = pins?.let { SealedSecretSender(seal, it, signer, delivery::send) },
            machineChecks = pins?.let {
                LiveMachineChecks(
                    paired = runtime.allHostsProvider, pins = it, seal = seal,
                    calls = LiveMachineCheckCalls(runtime) { environmentId -> coreClient.pairingHost.reconnectEnvironment(environmentId) },
                    takesPart = { environmentId -> SecretIntakeHosts.hasSaid(environmentId, HostSecretFeature.MACHINE_CHECK) },
                )
            },
            sealingSetup = LiveSealingSetupCalls(coreClient),
            approvalSigner = signer,
            sealingContext = Dispatchers.Default,
            onScanMachine = { path -> scanTarget(path)?.let(navigator::navigate) },
            binding = SecretOfferBinding(
                threadId = ids.threadId,
                requestId = request.requestId,
                kind = if (facts.oneTimeCode) "code" else request.kind.name.lowercase(Locale.ROOT),
                delivery = known?.delivery,
                origin = facts.canonicalOrigin,
            ),
            remoteVault = liveRemoteVaultCalls(runtime, ref?.threadId ?: ids.threadId, coreClient as? LiveViewHostRpc),
            confirmPerson = personCheck?.let { check -> { title, site, card -> check.authorize(title, site, card) } },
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
    val known by OnePasswordAccounts.byEnvironment.collectAsStateWithLifecycle()
    LaunchedEffect(coreClient, environmentId) { liveSecretProvidersClient(coreClient, environmentId)?.list() }
    return remember(known, environmentId) { onePasswordProviders(known[environmentId].orEmpty()) }
}

/** The accounts as sources of a secret. Their ids go into the references. */
internal fun onePasswordProviders(accounts: List<OnePasswordAccount>): List<InboxSecretProvider> =
    accounts.map { InboxSecretProvider(it.id, displayLabel(it.title) ?: it.id) }

/** The camera page. A computer this phone knows is compared with its saved keys there, before anything is dialled. */
private fun scanTarget(path: SecretAnswerPath): GoatRoute? {
    val known = path.sealing?.target?.environmentId ?: path.transport.takeIf { path.hub == null }
    return SettingsSuiteRoutes.goatRoute(SettingsTarget.PairMachine(ConnectHubIntent.ADD_SERVER, routeFor = known))
}

/** The way an answer to this request takes: with several hubs in front of one computer, the check has to go through the hub that carries it. */
private fun LiveGoatCoreClientRuntime.answerRoute(ref: InboxRequestRef?, environmentId: String): Pair<String?, JSONObject?> {
    val row = ref?.let { frames.inbox.find(InboxRef(it.environmentId, it.threadId, it.itemId, it.requestId)) }?.row
        ?: return resolveTransportAndMachine(ref?.environmentId ?: environmentId)
    return row.routeEnvironmentId to row.routeMachine?.let { JSONObject().put("nodeId", it.nodeId).put("name", it.name) }
}

/** [machine] is only used to look a computer up in [paired]. What a hub says about it is never taken over. */
internal fun secretAnswerPath(transport: String?, machine: JSONObject?, paired: List<PersistedPairedHost>): SecretAnswerPath {
    // Another id could be an alias that a hub made up, so an answer is sealed only for the record with exactly this one.
    fun exact(id: String?) = id?.takeIf { it.isNotBlank() }?.let { wanted -> paired.firstOrNull { it.environmentId == wanted } }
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
        sealing = if (machine == null) null else exact(transport)?.let { SealingRoute(exact(machine.opt("nodeId") as? String)?.machineKeys, it.machineKeys, it.deviceId) },
    )
}
