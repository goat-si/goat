package si.goat.mobile.features.settings.provideraccounts

import java.lang.ref.WeakReference
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import org.json.JSONObject
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.persistence.HotShellOverlayGoatCoreClient
import si.goat.mobile.core.rpc.CutoverGatedGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.settings.LiveSettingsSuiteService
import si.goat.mobile.features.settings.PreviewSettingsSuiteService
import si.goat.mobile.features.settings.SettingsSuiteService
import si.goat.mobile.features.threads.SEPARATE_ACCOUNT_DRIVERS
import si.goat.mobile.features.threads.providerInstanceDisplayName
import si.goat.mobile.preview.PreviewGoatCoreClient

/**
 * Client contract for all 5 `provider_auth_*` frames (`crates/goat2-contracts/src/subscribe/client_frame_providers_bots.rs:1275-1390`)
 * plus `refresh_providers` and reactive `HostFrame::Providers` state.
 */
interface ProviderAuthClient {
    val environments: StateFlow<Map<String, ProviderEnvironmentSnapshot>>

    fun snapshot(environmentId: String): ProviderEnvironmentSnapshot? = environments.value[environmentId]

    suspend fun refreshProviders(
        environmentId: String,
        instanceId: String? = null,
        refreshModels: Boolean = false,
    ): CoreValueResult<ProviderEnvironmentSnapshot>

    suspend fun startProviderAuth(
        environmentId: String,
        instanceId: String,
        methodId: String? = null,
    ): CoreValueResult<ProviderAuthState>

    suspend fun respondProviderAuth(
        environmentId: String,
        instanceId: String,
        flowId: String,
        interactionId: String,
        response: ProviderAuthResponse,
    ): CoreValueResult<ProviderAuthState>

    suspend fun completeProviderAuth(
        environmentId: String,
        instanceId: String,
        flowId: String,
        callbackUrl: String,
    ): CoreValueResult<ProviderAuthState>

    suspend fun cancelProviderAuth(
        environmentId: String,
        instanceId: String,
        flowId: String,
    ): CoreValueResult<ProviderAuthState>

    suspend fun logoutProviderAuth(
        environmentId: String,
        instanceId: String,
    ): CoreValueResult<ProviderAuthState>

    /** Creates or changes one account of a driver that keeps separate sign-ins. */
    suspend fun setProviderInstance(environmentId: String, write: ProviderInstanceWrite): CoreValueResult<Unit>

    /** Removes an extra account with its settings and sign-in. A driver's first account is refused. */
    suspend fun deleteProviderInstance(environmentId: String, instanceId: String): CoreValueResult<Unit>

    /** The account colour picked on this phone, null for the automatic one. */
    fun pickedAccent(environmentId: String, instanceId: String): String?

    fun pickAccent(environmentId: String, instanceId: String, accent: String?)

    companion object {
        const val METHOD_SET_PROVIDER_INSTANCE: String = "set_provider_instance"

        /** A create asked for an id that another account has. */
        const val ERROR_INSTANCE_EXISTS: String = "instance_exists"
        const val METHOD_DELETE_PROVIDER_INSTANCE: String = "delete_provider_instance"
        const val METHOD_PROVIDER_AUTH_START: String = "provider_auth_start"
        const val METHOD_PROVIDER_AUTH_RESPOND: String = "provider_auth_respond"
        const val METHOD_PROVIDER_AUTH_COMPLETE: String = "provider_auth_complete"
        const val METHOD_PROVIDER_AUTH_CANCEL: String = "provider_auth_cancel"
        const val METHOD_PROVIDER_AUTH_LOGOUT: String = "provider_auth_logout"
        const val METHOD_REFRESH_PROVIDERS: String = "refresh_providers"
        const val CAPABILITY_PROVIDER_AUTH: String = "provider_auth"
    }
}

/** Thread-safe reactive cache of `HostFrame::Providers` entries hydrated per environment. */
internal class LiveProviderAccountsStore {
    private val lock = Any()
    private val entriesByEnv = LinkedHashMap<String, List<ProviderAccountRecord>>()
    @Volatile internal var accentPreferences = ProviderAccentPreferences()
    private val _version = MutableStateFlow(0L)
    val version: StateFlow<Long> = _version.asStateFlow()

    fun receiveProvidersFrame(targetEnvId: String, root: JSONObject) {
        val envId = targetEnvId.trim()
        if (envId.isEmpty()) return
        val parsed = ProviderAuthWireCodec.parseProvidersFrame(root)
        synchronized(lock) {
            if (parsed == null) {
                entriesByEnv.remove(envId)
            } else {
                entriesByEnv[envId] = withLooks(envId, parsed)
            }
        }
        _version.value += 1L
    }

    /** Colours the accounts of [environmentId] again after a pick on this phone. */
    fun recolor(environmentId: String) {
        synchronized(lock) { entriesByEnv[environmentId]?.let { entriesByEnv[environmentId] = withLooks(environmentId, it) } }
        _version.value += 1L
    }

    /** Takes a removed account off the list before the computer's next list arrives. */
    fun removeEntry(environmentId: String, instanceId: String) {
        synchronized(lock) {
            entriesByEnv[environmentId]?.let { all -> entriesByEnv[environmentId] = withLooks(environmentId, all.filterNot { it.instanceId == instanceId }) }
        }
        _version.value += 1L
    }

    private fun withLooks(environmentId: String, records: List<ProviderAccountRecord>): List<ProviderAccountRecord> =
        records.withAccountLooks { accentPreferences.get(environmentId, it) }

    fun updateAuthState(environmentId: String, instanceId: String, authState: ProviderAuthState) {
        synchronized(lock) {
            val existing = entriesByEnv[environmentId] ?: return
            entriesByEnv[environmentId] = existing.map { record ->
                if (record.instanceId == instanceId) {
                    val nextStatus = if (authState.phase == ProviderAuthPhase.SUCCEEDED) "authenticated" else record.authStatus
                    record.copy(authStatus = nextStatus, authFlow = authState)
                } else {
                    record
                }
            }
        }
        _version.value += 1L
    }

    fun markLoggedOut(environmentId: String, instanceId: String, authState: ProviderAuthState) {
        synchronized(lock) {
            val existing = entriesByEnv[environmentId] ?: return
            entriesByEnv[environmentId] = existing.map { record ->
                if (record.instanceId == instanceId) {
                    record.copy(authStatus = "unauthenticated", email = null, authFlow = authState)
                } else {
                    record
                }
            }
        }
        _version.value += 1L
    }

    fun clearEnvironment(environmentId: String) {
        synchronized(lock) { entriesByEnv.remove(environmentId) }
        _version.value += 1L
    }

    fun entries(environmentId: String): List<ProviderAccountRecord>? =
        synchronized(lock) { entriesByEnv[environmentId] }

    fun allEnvironmentIds(): Set<String> =
        synchronized(lock) { entriesByEnv.keys.toSet() }
}

/**
 * Live [ProviderAuthClient] backed by [LiveGoatCoreClientRuntime] canonical RPCs.
 *
 * Enforces `crates/goat2-host-ws/src/ws/phone_policy.rs:735-739` (`provider_auth` capability gate),
 * remote peer `remoteProviderFlows`/`remoteSettings` gates, stale flow/interaction fencing,
 * and strict error redaction for secret-bearing frames (`provider_auth_respond`, `provider_auth_complete`).
 */
internal class LiveProviderAuthClient(
    private val runtime: LiveGoatCoreClientRuntime,
    private val store: LiveProviderAccountsStore = runtime.frames.usageAndCatalog.providerAccountsStore,
) : ProviderAuthClient {
    private val _environments = MutableStateFlow<Map<String, ProviderEnvironmentSnapshot>>(emptyMap())
    override val environments: StateFlow<Map<String, ProviderEnvironmentSnapshot>> = _environments.asStateFlow()

    init {
        syncSnapshots()
        runtime.scope.launch {
            combine(store.version, runtime.workspaceFlow) { _, _ -> Unit }.collect {
                syncSnapshots()
            }
        }
    }

    private fun freshCid(): String = "crq-${UUID.randomUUID()}"

    fun syncSnapshots(): Map<String, ProviderEnvironmentSnapshot> {
        val ws = runtime.workspaceFlow.value
        val hostLabels = ws.hosts.associate { it.id to it.name.ifBlank { it.id } }
        val envIds = LinkedHashSet<String>().apply {
            ws.hosts.forEach { add(it.id) }
            addAll(store.allEnvironmentIds())
        }
        val built = LinkedHashMap<String, ProviderEnvironmentSnapshot>(envIds.size)
        for (envId in envIds) {
            val connected = runtime.isConnected(envId)
            val entries = store.entries(envId).orEmpty()
            val canManage = connected && canManageProvidersOn(envId)
            built[envId] = ProviderEnvironmentSnapshot(
                environmentId = envId,
                label = hostLabels[envId] ?: envId,
                connected = connected,
                canManageProviders = canManage,
                canRefreshProviders = connected,
                providers = entries,
            )
        }
        _environments.value = built
        return built
    }

    override fun snapshot(environmentId: String): ProviderEnvironmentSnapshot? =
        syncSnapshots()[environmentId]

    private fun canManageProvidersOn(targetEnvId: String): Boolean {
        val (transportEnv, machineRef) = runtime.resolveTransportAndMachine(targetEnvId)
        if (transportEnv.isNullOrBlank() || machineRef != null) return false
        return runtime.frames.hostSupportsCapability(transportEnv, ProviderAuthClient.CAPABILITY_PROVIDER_AUTH)
    }

    override suspend fun refreshProviders(
        environmentId: String,
        instanceId: String?,
        refreshModels: Boolean,
    ): CoreValueResult<ProviderEnvironmentSnapshot> {
        val envId = environmentId.trim()
        if (envId.isEmpty()) return CoreValueResult.Failure("Environment is required.")
        val (transportEnv, machineRef) = runtime.resolveTransportAndMachine(envId)
        if (transportEnv.isNullOrBlank()) {
            return CoreValueResult.Failure("Host is not connected.", isUnavailable = true)
        }
        val params = JSONObject().put("refreshModels", refreshModels).apply {
            instanceId?.trim()?.takeIf { it.isNotEmpty() }?.let { put("instanceId", it) }
            machineRef?.let { put("machine", it) }
        }
        return when (val res = runtime.performCanonicalRpc(transportEnv, ProviderAuthClient.METHOD_REFRESH_PROVIDERS, params, freshCid())) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> {
                val snap = syncSnapshots()[envId] ?: ProviderEnvironmentSnapshot(
                    environmentId = envId,
                    label = envId,
                    connected = runtime.isConnected(envId),
                    canManageProviders = canManageProvidersOn(envId),
                    canRefreshProviders = runtime.isConnected(envId),
                    providers = store.entries(envId).orEmpty(),
                )
                CoreValueResult.Success(snap)
            }
        }
    }

    override suspend fun startProviderAuth(
        environmentId: String,
        instanceId: String,
        methodId: String?,
    ): CoreValueResult<ProviderAuthState> {
        val fields = JSONObject().apply {
            methodId?.trim()?.takeIf { it.isNotEmpty() }?.let { put("methodId", it) }
        }
        return performProviderAuth(
            method = ProviderAuthClient.METHOD_PROVIDER_AUTH_START,
            environmentId = environmentId,
            instanceId = instanceId,
            extraParams = fields,
            containsSecrets = false,
        )
    }

    override suspend fun respondProviderAuth(
        environmentId: String,
        instanceId: String,
        flowId: String,
        interactionId: String,
        response: ProviderAuthResponse,
    ): CoreValueResult<ProviderAuthState> {
        val envId = environmentId.trim()
        val instId = instanceId.trim()
        val entry = store.entries(envId)?.firstOrNull { it.instanceId == instId }
            ?: return CoreValueResult.Failure(MSG_PROVIDER_UNAVAILABLE, isUnavailable = true)
        val interaction = entry.effectiveAuthState.interaction
        val matchesInteraction = when (response) {
            is ProviderAuthResponse.Browser -> interaction is ProviderAuthInteraction.Browser
            is ProviderAuthResponse.Terminal -> interaction is ProviderAuthInteraction.Terminal
            is ProviderAuthResponse.Credentials -> interaction is ProviderAuthInteraction.Credentials
        }
        if (!matchesInteraction) {
            return CoreValueResult.Failure(MSG_EXPIRED_SIGN_IN)
        }
        val encoded = ProviderAuthWireCodec.encodeAuthResponse(response)
            ?: return CoreValueResult.Failure("Invalid sign-in response.")
        val fields = JSONObject().put("response", encoded)
        return performProviderAuth(
            method = ProviderAuthClient.METHOD_PROVIDER_AUTH_RESPOND,
            environmentId = envId,
            instanceId = instId,
            flowId = flowId,
            interactionId = interactionId,
            extraParams = fields,
            containsSecrets = true,
        )
    }

    override suspend fun completeProviderAuth(
        environmentId: String,
        instanceId: String,
        flowId: String,
        callbackUrl: String,
    ): CoreValueResult<ProviderAuthState> {
        val validated = ProviderAuthWireCodec.validateCallbackUrl(callbackUrl)
            ?: return CoreValueResult.Failure("Enter a valid sign-in callback URL.")
        val fields = JSONObject().put("callbackUrl", validated)
        return performProviderAuth(
            method = ProviderAuthClient.METHOD_PROVIDER_AUTH_COMPLETE,
            environmentId = environmentId,
            instanceId = instanceId,
            flowId = flowId,
            extraParams = fields,
            containsSecrets = true,
        )
    }

    override suspend fun cancelProviderAuth(
        environmentId: String,
        instanceId: String,
        flowId: String,
    ): CoreValueResult<ProviderAuthState> = performProviderAuth(
        method = ProviderAuthClient.METHOD_PROVIDER_AUTH_CANCEL,
        environmentId = environmentId,
        instanceId = instanceId,
        flowId = flowId,
        containsSecrets = false,
    )

    override suspend fun logoutProviderAuth(
        environmentId: String,
        instanceId: String,
    ): CoreValueResult<ProviderAuthState> = performProviderAuth(
        method = ProviderAuthClient.METHOD_PROVIDER_AUTH_LOGOUT,
        environmentId = environmentId,
        instanceId = instanceId,
        containsSecrets = false,
    )

    private suspend fun performProviderAuth(
        method: String,
        environmentId: String,
        instanceId: String,
        flowId: String? = null,
        interactionId: String? = null,
        extraParams: JSONObject = JSONObject(),
        containsSecrets: Boolean,
    ): CoreValueResult<ProviderAuthState> {
        val envId = environmentId.trim()
        val instId = instanceId.trim()
        if (envId.isEmpty() || instId.isEmpty()) {
            return CoreValueResult.Failure(MSG_PROVIDER_UNAVAILABLE, isUnavailable = true)
        }
        managementRefusal(envId)?.let { return it }
        val transportEnv = runtime.resolveTransportAndMachine(envId).first
        val entry = store.entries(envId)?.firstOrNull { it.instanceId == instId }
            ?: return CoreValueResult.Failure(MSG_PROVIDER_UNAVAILABLE, isUnavailable = true)
        if (!entry.canUseAuth) {
            return CoreValueResult.Failure(MSG_PROVIDER_UNAVAILABLE, isUnavailable = true)
        }
        if (flowId != null) {
            val cleanFlow = flowId.trim()
            val currentAuth = entry.effectiveAuthState
            if (cleanFlow.isEmpty() || currentAuth.flowId != cleanFlow) {
                return CoreValueResult.Failure(MSG_EXPIRED_SIGN_IN)
            }
            if (interactionId != null && currentAuth.interaction?.id != interactionId.trim()) {
                return CoreValueResult.Failure(MSG_EXPIRED_SIGN_IN)
            }
        }
        if (method == ProviderAuthClient.METHOD_PROVIDER_AUTH_START &&
            !entry.canAuthenticate && !entry.driver.equals("acpRegistry", ignoreCase = true)
        ) {
            return CoreValueResult.Failure(MSG_PROVIDER_UNAVAILABLE, isUnavailable = true)
        }
        if (method == ProviderAuthClient.METHOD_PROVIDER_AUTH_LOGOUT && !entry.allowsLogout) {
            return CoreValueResult.Failure(MSG_PROVIDER_UNAVAILABLE, isUnavailable = true)
        }

        val params = JSONObject(extraParams.toString()).put("instanceId", instId).apply {
            flowId?.trim()?.let { put("flowId", it) }
            interactionId?.trim()?.let { put("interactionId", it) }
        }
        val rpcRes = runtime.performCanonicalRpc(transportEnv, method, params, freshCid())
        if (rpcRes is CoreValueResult.Failure) {
            return if (containsSecrets) {
                // Host errors for credentials, terminal input, and callback URLs may echo secrets.
                CoreValueResult.Failure(MSG_UPDATE_FAILED, isUnavailable = rpcRes.isUnavailable)
            } else {
                rpcRes
            }
        }
        val raw = (rpcRes as CoreValueResult.Success).value
        val next = ProviderAuthWireCodec.parseAuthStateCommandResult(raw)
            ?: return CoreValueResult.Failure(MSG_EXPIRED_SIGN_IN)
        if (next.instanceId != instId) {
            return CoreValueResult.Failure(MSG_EXPIRED_SIGN_IN)
        }
        if (flowId != null && next.flowId != null && next.flowId != flowId.trim()) {
            return CoreValueResult.Failure(MSG_EXPIRED_SIGN_IN)
        }
        if (method == ProviderAuthClient.METHOD_PROVIDER_AUTH_LOGOUT) {
            store.markLoggedOut(envId, instId, next)
        } else {
            store.updateAuthState(envId, instId, next)
        }
        syncSnapshots()
        return CoreValueResult.Success(next)
    }

    /**
     * Why this phone cannot change provider accounts of [envId], or null when it can. Sign-in, adding, editing and removing
     * share it: current computers refuse all of them from a phone and do not advertise the capability.
     */
    private fun managementRefusal(envId: String): CoreValueResult.Failure? {
        val (transportEnv, machineRef) = runtime.resolveTransportAndMachine(envId)
        return when {
            transportEnv.isNullOrBlank() -> CoreValueResult.Failure("Host is not connected.", isUnavailable = true)
            !runtime.frames.hostSupportsCapability(transportEnv, ProviderAuthClient.CAPABILITY_PROVIDER_AUTH) ->
                CoreValueResult.Failure(MSG_DESKTOP_ONLY, isUnavailable = true)
            machineRef != null -> CoreValueResult.Failure(MSG_PROVIDER_UNAVAILABLE, isUnavailable = true)
            else -> null
        }
    }

    override suspend fun setProviderInstance(environmentId: String, write: ProviderInstanceWrite): CoreValueResult<Unit> {
        val envId = environmentId.trim()
        managementRefusal(envId)?.let { return it }
        if (write.createOnly && write.clientRequestId.isNullOrBlank()) {
            return CoreValueResult.Failure("Account creation needs a request id.", errorCode = "invalid_request")
        }
        val listed = store.entries(envId)?.firstOrNull { it.instanceId.equals(write.instanceId, ignoreCase = true) }
        if (write.driver !in SEPARATE_ACCOUNT_DRIVERS || (!write.createOnly && listed != null && (listed.driver != write.driver || listed.instanceId != write.instanceId))) {
            return CoreValueResult.Failure(MSG_PROVIDER_UNAVAILABLE, isUnavailable = true)
        }
        val sent = sendInstanceChange(envId, ProviderAuthClient.METHOD_SET_PROVIDER_INSTANCE, write.toParams(), write.clientRequestId ?: freshCid())
        // The bridge hands over the class of a refusal, not its reason. The computer refuses a create with `conflict` when the id is
        // taken. Its only other conflict is one request id with two bodies, and every changed create gets a new id.
        val isTaken = write.createOnly && sent is CoreValueResult.Failure && sent.errorCode == "conflict"
        return if (isTaken) CoreValueResult.Failure((sent as CoreValueResult.Failure).message, errorCode = ProviderAuthClient.ERROR_INSTANCE_EXISTS) else sent
    }

    override suspend fun deleteProviderInstance(environmentId: String, instanceId: String): CoreValueResult<Unit> {
        val envId = environmentId.trim()
        managementRefusal(envId)?.let { return it }
        val entry = store.entries(envId)?.firstOrNull { it.instanceId == instanceId }
        if (entry?.isAccountRemovable != true) return CoreValueResult.Failure(MSG_PROVIDER_UNAVAILABLE, isUnavailable = true)
        val result = sendInstanceChange(envId, ProviderAuthClient.METHOD_DELETE_PROVIDER_INSTANCE, JSONObject().put("instanceId", instanceId))
        if (result is CoreValueResult.Success) {
            store.removeEntry(envId, instanceId)
            syncSnapshots()
        }
        return result
    }

    private suspend fun sendInstanceChange(envId: String, method: String, params: JSONObject, requestId: String = freshCid()): CoreValueResult<Unit> =
        when (val sent = runtime.performCanonicalRpc(runtime.resolveTransportAndMachine(envId).first, method, params, requestId)) {
            is CoreValueResult.Failure -> sent
            is CoreValueResult.Success -> CoreValueResult.Success(Unit)
        }

    override fun pickedAccent(environmentId: String, instanceId: String): String? = store.accentPreferences.get(environmentId, instanceId)

    override fun pickAccent(environmentId: String, instanceId: String, accent: String?) {
        runtime.frames.pickProviderAccent(environmentId, instanceId, accent)
        syncSnapshots()
    }

    companion object {
        const val MSG_PROVIDER_UNAVAILABLE: String = "Provider accounts are unavailable on this machine."
        const val MSG_DESKTOP_ONLY: String = "Provider sign-in and log-out can only be changed from GOAT on desktop."
        const val MSG_EXPIRED_SIGN_IN: String = "This provider sign-in is no longer current."
        const val MSG_UPDATE_FAILED: String = "Could not update provider sign-in."
    }
}

/** Preview-only in-memory [ProviderAuthClient] supporting all 5 flows for debug previews and UI tests. */
internal class PreviewProviderAuthClient : ProviderAuthClient {
    private val _environments = MutableStateFlow(
        mapOf(
            "preview-mac" to ProviderEnvironmentSnapshot(
                environmentId = "preview-mac",
                label = "Mac Studio",
                connected = true,
                canManageProviders = true,
                canRefreshProviders = true,
                providers = listOf(
                    ProviderAccountRecord(
                        instanceId = "codex",
                        driver = "codex",
                        displayName = "Codex",
                        enabled = true,
                        installed = true,
                        authStatus = "authenticated",
                        email = "builder@goat.si",
                        canAuthenticate = true,
                        canLogout = true,
                    ),
                    ProviderAccountRecord(
                        instanceId = "claude",
                        driver = "claudeAgent",
                        displayName = "Claude",
                        enabled = true,
                        installed = true,
                        authStatus = "unauthenticated",
                        canAuthenticate = true,
                        canLogout = true,
                    ),
                ),
            ),
        ),
    )
    override val environments: StateFlow<Map<String, ProviderEnvironmentSnapshot>> = _environments.asStateFlow()

    override suspend fun refreshProviders(environmentId: String, instanceId: String?, refreshModels: Boolean): CoreValueResult<ProviderEnvironmentSnapshot> =
        environments.value[environmentId]?.let { CoreValueResult.Success(it) }
            ?: CoreValueResult.Failure("Environment not found.", isUnavailable = true)

    override suspend fun startProviderAuth(environmentId: String, instanceId: String, methodId: String?): CoreValueResult<ProviderAuthState> {
        val next = ProviderAuthState(
            instanceId = instanceId,
            phase = ProviderAuthPhase.WAITING,
            flowId = "preview-flow-$instanceId",
            authorizationUrl = "https://auth.example.com/authorize?provider=$instanceId",
            message = "Open the sign-in page to continue.",
            interaction = ProviderAuthInteraction.Browser(
                id = "int-browser-1",
                url = "https://auth.example.com/authorize?provider=$instanceId",
                requiresConsent = false,
                acceptsCallback = true,
            ),
        )
        mutateProvider(environmentId, instanceId) { it.copy(authFlow = next) }
        return CoreValueResult.Success(next)
    }

    override suspend fun respondProviderAuth(
        environmentId: String,
        instanceId: String,
        flowId: String,
        interactionId: String,
        response: ProviderAuthResponse,
    ): CoreValueResult<ProviderAuthState> {
        val next = ProviderAuthState(
            instanceId = instanceId,
            phase = ProviderAuthPhase.SUCCEEDED,
            flowId = flowId,
            message = "Signed in.",
        )
        mutateProvider(environmentId, instanceId) { it.copy(authStatus = "authenticated", authFlow = next) }
        return CoreValueResult.Success(next)
    }

    override suspend fun completeProviderAuth(
        environmentId: String,
        instanceId: String,
        flowId: String,
        callbackUrl: String,
    ): CoreValueResult<ProviderAuthState> {
        if (ProviderAuthWireCodec.validateCallbackUrl(callbackUrl) == null) {
            return CoreValueResult.Failure("Enter a valid sign-in callback URL.")
        }
        val next = ProviderAuthState(
            instanceId = instanceId,
            phase = ProviderAuthPhase.SUCCEEDED,
            flowId = flowId,
            message = "Signed in.",
        )
        mutateProvider(environmentId, instanceId) { it.copy(authStatus = "authenticated", authFlow = next) }
        return CoreValueResult.Success(next)
    }

    override suspend fun cancelProviderAuth(environmentId: String, instanceId: String, flowId: String): CoreValueResult<ProviderAuthState> {
        val next = ProviderAuthState(instanceId = instanceId, phase = ProviderAuthPhase.CANCELLED, flowId = null, message = "Sign-in cancelled.")
        mutateProvider(environmentId, instanceId) { it.copy(authFlow = next) }
        return CoreValueResult.Success(next)
    }

    override suspend fun logoutProviderAuth(environmentId: String, instanceId: String): CoreValueResult<ProviderAuthState> {
        val next = ProviderAuthState.idle(instanceId)
        mutateProvider(environmentId, instanceId) { it.copy(authStatus = "unauthenticated", email = null, authFlow = next) }
        return CoreValueResult.Success(next)
    }

    private val accents = ProviderAccentPreferences()
    private val createAnswers = mutableMapOf<String, Pair<ProviderInstanceWrite, CoreValueResult<Unit>>>()

    override suspend fun setProviderInstance(environmentId: String, write: ProviderInstanceWrite): CoreValueResult<Unit> {
        val requestKey = write.clientRequestId?.let { "$environmentId:$it" }
        if (write.createOnly && requestKey == null) return CoreValueResult.Failure("Account creation needs a request id.", errorCode = "invalid_request")
        if (write.createOnly && requestKey != null) {
            createAnswers[requestKey]?.let { (original, answer) ->
                return if (original == write) answer else CoreValueResult.Failure("Request differs from the original.", errorCode = "idempotency_conflict")
            }
            if (snapshot(environmentId)?.providers?.any { it.instanceId.equals(write.instanceId, ignoreCase = true) } == true) {
                val conflict = CoreValueResult.Failure("Account already exists.", errorCode = ProviderAuthClient.ERROR_INSTANCE_EXISTS)
                createAnswers[requestKey] = write to conflict
                return conflict
            }
        }
        val automatic = snapshot(environmentId)?.providers?.firstOrNull { it.instanceId == write.instanceId }?.accountName
        val name = providerInstanceDisplayName(write.driver, write.instanceId, write.displayName, automatic)
        if (snapshot(environmentId)?.providers?.any { it.instanceId == write.instanceId } == true) {
            mutateProvider(environmentId, write.instanceId) { it.copy(displayName = name, wireDisplayName = write.displayName, enabled = write.enabled) }
        } else {
            val added = ProviderAccountRecord(
                write.instanceId, write.driver, name, write.enabled, installed = true, authStatus = "unauthenticated",
                canAuthenticate = true, canLogout = true, wireDisplayName = write.displayName,
            )
            changeProviders(environmentId) { it + added }
        }
        val answer = CoreValueResult.Success(Unit)
        if (write.createOnly && requestKey != null) createAnswers[requestKey] = write to answer
        return answer
    }

    override suspend fun deleteProviderInstance(environmentId: String, instanceId: String): CoreValueResult<Unit> {
        if (snapshot(environmentId)?.providers?.firstOrNull { it.instanceId == instanceId }?.isAccountRemovable != true) {
            return CoreValueResult.Failure(LiveProviderAuthClient.MSG_PROVIDER_UNAVAILABLE, isUnavailable = true)
        }
        changeProviders(environmentId) { all -> all.filterNot { it.instanceId == instanceId } }
        return CoreValueResult.Success(Unit)
    }

    override fun pickedAccent(environmentId: String, instanceId: String): String? = accents.get(environmentId, instanceId)

    override fun pickAccent(environmentId: String, instanceId: String, accent: String?) {
        accents.set(environmentId, instanceId, accent)
        changeProviders(environmentId) { it }
    }

    private fun mutateProvider(environmentId: String, instanceId: String, transform: (ProviderAccountRecord) -> ProviderAccountRecord) {
        changeProviders(environmentId) { all -> all.map { if (it.instanceId == instanceId) transform(it) else it } }
    }

    private fun changeProviders(environmentId: String, change: (List<ProviderAccountRecord>) -> List<ProviderAccountRecord>) {
        _environments.update { current ->
            val env = current[environmentId] ?: return@update current
            current + (environmentId to env.copy(providers = change(env.providers).withAccountLooks { accents.get(environmentId, it) }))
        }
    }
}

/** Zero-reflection registry connecting [LiveSettingsSuiteService] and [CutoverGatedGoatCoreClient] to [ProviderAuthClient]. */
internal object ProviderAuthClientRegistry {
    private val clientsByService = ConcurrentHashMap<Int, Pair<WeakReference<LiveSettingsSuiteService>, LiveProviderAuthClient>>()
    @Volatile private var activeLiveClient: WeakReference<LiveProviderAuthClient>? = null
    @Volatile private var cutoverWrapperRef: WeakReference<SettingsSuiteService>? = null
    private val previewSingleton: PreviewProviderAuthClient by lazy { PreviewProviderAuthClient() }

    fun registerLiveService(service: LiveSettingsSuiteService): LiveProviderAuthClient {
        val key = System.identityHashCode(service)
        val existing = clientsByService[key]
        if (existing != null && existing.first.get() === service) {
            activeLiveClient = WeakReference(existing.second)
            return existing.second
        }
        val created = LiveProviderAuthClient(service.runtime)
        clientsByService[key] = WeakReference(service) to created
        activeLiveClient = WeakReference(created)
        return created
    }

    fun onClientAttached(client: GoatCoreClient) {
        cutoverWrapperRef = if (client is CutoverGatedGoatCoreClient || client is HotShellOverlayGoatCoreClient) {
            WeakReference(client.settingsSuite)
        } else {
            null
        }
        (client.settingsSuite as? LiveSettingsSuiteService)?.let(::registerLiveService)
    }

    fun resolve(service: SettingsSuiteService): ProviderAuthClient? {
        if (service is LiveSettingsSuiteService) return registerLiveService(service).also { it.syncSnapshots() }
        if (service is PreviewSettingsSuiteService) return previewSingleton
        val wrapper = cutoverWrapperRef?.get()
        if (wrapper != null && service === wrapper) {
            return activeLiveClient?.get()?.also { it.syncSnapshots() }
        }
        return null
    }

    fun resolveForClient(client: GoatCoreClient): ProviderAuthClient? = when (client) {
        is LiveGoatCoreClient -> resolve(client.settingsSuite)
        is PreviewGoatCoreClient -> previewSingleton
        is CutoverGatedGoatCoreClient, is HotShellOverlayGoatCoreClient -> {
            onClientAttached(client)
            resolve(client.settingsSuite)
        }
        else -> resolve(client.settingsSuite)
    }

    internal fun resetForTesting() {
        clientsByService.clear()
        activeLiveClient = null
        cutoverWrapperRef = null
    }
}

/** Resolves the [ProviderAuthClient] for any [GoatCoreClient] (live, cutover-gated, or preview). */
fun GoatCoreClient.providerAuthClient(): ProviderAuthClient? = ProviderAuthClientRegistry.resolveForClient(this)
