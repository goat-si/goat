package si.goat.mobile.features.settings.provideraccounts

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.features.devtools.CoreValueResult

data class ProviderSignOutTarget(
    val environmentId: String,
    val environmentLabel: String,
    val instanceId: String,
    val displayName: String,
)

data class ProviderAuthUiState(
    val environments: Map<String, ProviderEnvironmentSnapshot> = emptyMap(),
    val busyKeys: Set<String> = emptySet(),
    val refreshingEnvs: Set<String> = emptySet(),
    val choosingMethodKey: String? = null,
    val errorByKey: Map<String, String> = emptyMap(),
    val envErrorById: Map<String, String> = emptyMap(),
    val draftValuesByKey: Map<String, Map<String, String>> = emptyMap(),
    val revealedEmailKeys: Set<String> = emptySet(),
    val pendingSignOut: ProviderSignOutTarget? = null,
)

/**
 * State controller for Settings > Provider accounts (`P0-A4`).
 * Manages all 5 `provider_auth_*` frames, method selection, browser consent & callback URL paste,
 * terminal/credential secret wiping on submit/cancel/dispose, and sign-out confirmation.
 */
class ProviderAuthController(
    private val client: ProviderAuthClient,
    private val scope: CoroutineScope,
) {
    private val _uiState = MutableStateFlow(ProviderAuthUiState(environments = client.environments.value))
    val uiState: StateFlow<ProviderAuthUiState> = _uiState.asStateFlow()

    /** Adding, editing and removing accounts. */
    val accounts = ProviderAccountsController(client, this, scope)

    private val observedFlowKeyByAccount = HashMap<String, Pair<String?, String?>>()

    init {
        scope.launch {
            client.environments.collect { envs ->
                _uiState.update { current ->
                    val nextDrafts = LinkedHashMap(current.draftValuesByKey)
                    for ((envId, snap) in envs) {
                        for (provider in snap.providers) {
                            val key = accountKey(envId, provider.instanceId)
                            val token = provider.effectiveAuthState.flowId to provider.effectiveAuthState.interaction?.id
                            val previous = observedFlowKeyByAccount.put(key, token)
                            if (previous != null && previous != token) {
                                // Clear sensitive credential/terminal/callback drafts when flow or interaction advances.
                                nextDrafts.remove(key)
                            }
                        }
                    }
                    current.copy(environments = envs, draftValuesByKey = nextDrafts)
                }
            }
        }
    }

    fun syncNow() {
        if (client is LiveProviderAuthClient) {
            client.syncSnapshots()
        }
    }

    fun updateDraftValue(environmentId: String, instanceId: String, field: String, value: String, limit: Int = 16_384) {
        val key = accountKey(environmentId, instanceId)
        val clipped = value.take(limit)
        _uiState.update { current ->
            val existing = current.draftValuesByKey[key].orEmpty()
            current.copy(draftValuesByKey = current.draftValuesByKey + (key to (existing + (field to clipped))))
        }
    }

    fun clearDrafts(environmentId: String, instanceId: String) {
        val key = accountKey(environmentId, instanceId)
        _uiState.update { it.copy(draftValuesByKey = it.draftValuesByKey - key) }
    }

    fun clearAllDrafts() {
        _uiState.update { it.copy(draftValuesByKey = emptyMap()) }
    }

    fun toggleRevealEmail(environmentId: String, instanceId: String) {
        val key = accountKey(environmentId, instanceId)
        _uiState.update { current ->
            val next = if (key in current.revealedEmailKeys) current.revealedEmailKeys - key else current.revealedEmailKeys + key
            current.copy(revealedEmailKeys = next)
        }
    }

    fun reportError(environmentId: String, instanceId: String, message: String) {
        val key = accountKey(environmentId, instanceId)
        _uiState.update { it.copy(errorByKey = it.errorByKey + (key to message)) }
    }

    internal fun reportEnvironmentError(environmentId: String, message: String) {
        _uiState.update { it.copy(envErrorById = it.envErrorById + (environmentId to message)) }
    }

    internal fun clearAccountError(environmentId: String, instanceId: String) {
        _uiState.update { it.copy(errorByKey = it.errorByKey - accountKey(environmentId, instanceId)) }
    }

    /** Runs a change of one account with its row busy; when it succeeds, what was typed or revealed for the account is dropped. */
    internal fun runAccountChange(environmentId: String, instanceId: String, change: suspend () -> CoreValueResult<Unit>) {
        val key = accountKey(environmentId, instanceId)
        if (key in _uiState.value.busyKeys) return
        _uiState.update { it.copy(busyKeys = it.busyKeys + key, errorByKey = it.errorByKey - key) }
        scope.launch {
            try {
                when (val res = change()) {
                    is CoreValueResult.Success -> _uiState.update {
                        it.copy(
                            draftValuesByKey = it.draftValuesByKey - key,
                            revealedEmailKeys = it.revealedEmailKeys - key,
                            choosingMethodKey = it.choosingMethodKey.takeIf { choosing -> choosing != key },
                        )
                    }
                    is CoreValueResult.Failure -> _uiState.update {
                        it.copy(errorByKey = it.errorByKey + (key to res.message.ifBlank { ProviderAccountsController.MSG_SAVE_FAILED }))
                    }
                }
            } finally {
                _uiState.update { it.copy(busyKeys = it.busyKeys - key) }
            }
        }
    }

    fun chooseSignIn(environmentId: String, provider: ProviderAccountRecord) {
        val key = accountKey(environmentId, provider.instanceId)
        if (key in _uiState.value.busyKeys) return
        val methods = provider.effectiveAuthState.methods.orEmpty()
        if (methods.size > 1) {
            _uiState.update { it.copy(choosingMethodKey = key, errorByKey = it.errorByKey - key) }
        } else {
            startSignIn(environmentId, provider.instanceId, methodId = null)
        }
    }

    fun cancelChoosingMethod() {
        _uiState.update { it.copy(choosingMethodKey = null) }
    }

    fun startSignIn(environmentId: String, instanceId: String, methodId: String?) {
        val key = accountKey(environmentId, instanceId)
        if (key in _uiState.value.busyKeys) return
        _uiState.update {
            it.copy(
                busyKeys = it.busyKeys + key,
                choosingMethodKey = if (it.choosingMethodKey == key) null else it.choosingMethodKey,
                errorByKey = it.errorByKey - key,
            )
        }
        scope.launch {
            try {
                when (val res = client.startProviderAuth(environmentId, instanceId, methodId)) {
                    is CoreValueResult.Success -> _uiState.update { it.copy(errorByKey = it.errorByKey - key) }
                    is CoreValueResult.Failure -> _uiState.update {
                        it.copy(errorByKey = it.errorByKey + (key to res.message.ifBlank { LiveProviderAuthClient.MSG_UPDATE_FAILED }))
                    }
                }
            } finally {
                _uiState.update { it.copy(busyKeys = it.busyKeys - key) }
            }
        }
    }

    fun acceptBrowserConsent(environmentId: String, provider: ProviderAccountRecord, onAccepted: () -> Unit) {
        val auth = provider.effectiveAuthState
        val flowId = auth.flowId ?: return
        val interactionId = auth.interaction?.id ?: return
        val key = accountKey(environmentId, provider.instanceId)
        if (key in _uiState.value.busyKeys) return
        _uiState.update { it.copy(busyKeys = it.busyKeys + key, errorByKey = it.errorByKey - key) }
        scope.launch {
            var accepted = false
            try {
                when (val res = client.respondProviderAuth(environmentId, provider.instanceId, flowId, interactionId, ProviderAuthResponse.Browser())) {
                    is CoreValueResult.Success -> {
                        accepted = true
                        _uiState.update { it.copy(errorByKey = it.errorByKey - key) }
                    }
                    is CoreValueResult.Failure -> _uiState.update {
                        it.copy(errorByKey = it.errorByKey + (key to res.message.ifBlank { LiveProviderAuthClient.MSG_UPDATE_FAILED }))
                    }
                }
            } finally {
                _uiState.update { it.copy(busyKeys = it.busyKeys - key) }
            }
            if (accepted) onAccepted()
        }
    }

    fun submitTerminalResponse(environmentId: String, provider: ProviderAccountRecord) {
        val auth = provider.effectiveAuthState
        val flowId = auth.flowId ?: return
        val interactionId = auth.interaction?.id ?: return
        val key = accountKey(environmentId, provider.instanceId)
        val input = _uiState.value.draftValuesByKey[key]?.get(FIELD_TERMINAL).orEmpty()
        submitRespond(
            environmentId = environmentId,
            instanceId = provider.instanceId,
            flowId = flowId,
            interactionId = interactionId,
            response = ProviderAuthResponse.Terminal(data = "$input\r"),
        )
    }

    fun submitCredentials(environmentId: String, provider: ProviderAccountRecord) {
        val auth = provider.effectiveAuthState
        val flowId = auth.flowId ?: return
        val interactionId = auth.interaction?.id ?: return
        val key = accountKey(environmentId, provider.instanceId)
        val fields = (auth.interaction as? ProviderAuthInteraction.Credentials)?.fields.orEmpty()
        val drafts = _uiState.value.draftValuesByKey[key].orEmpty()
        val values = LinkedHashMap<String, String>(fields.size)
        for (field in fields) {
            values[field.name] = drafts[field.name].orEmpty()
        }
        submitRespond(
            environmentId = environmentId,
            instanceId = provider.instanceId,
            flowId = flowId,
            interactionId = interactionId,
            response = ProviderAuthResponse.Credentials(values),
        )
    }

    private fun submitRespond(
        environmentId: String,
        instanceId: String,
        flowId: String,
        interactionId: String,
        response: ProviderAuthResponse,
    ) {
        val key = accountKey(environmentId, instanceId)
        if (key in _uiState.value.busyKeys) return
        // Wipe ephemeral credentials/terminal input immediately before awaiting the RPC.
        _uiState.update { it.copy(busyKeys = it.busyKeys + key, draftValuesByKey = it.draftValuesByKey - key, errorByKey = it.errorByKey - key) }
        scope.launch {
            try {
                when (val res = client.respondProviderAuth(environmentId, instanceId, flowId, interactionId, response)) {
                    is CoreValueResult.Success -> _uiState.update { it.copy(errorByKey = it.errorByKey - key) }
                    is CoreValueResult.Failure -> _uiState.update {
                        it.copy(errorByKey = it.errorByKey + (key to res.message.ifBlank { LiveProviderAuthClient.MSG_UPDATE_FAILED }))
                    }
                }
            } finally {
                _uiState.update { it.copy(busyKeys = it.busyKeys - key) }
            }
        }
    }

    fun completeCallback(environmentId: String, provider: ProviderAccountRecord) {
        val auth = provider.effectiveAuthState
        val flowId = auth.flowId ?: return
        val key = accountKey(environmentId, provider.instanceId)
        val callbackUrl = _uiState.value.draftValuesByKey[key]?.get(FIELD_CALLBACK).orEmpty().trim()
        if (callbackUrl.isEmpty() || key in _uiState.value.busyKeys) return
        // Wipe callback URL containing OAuth code immediately before awaiting the RPC.
        _uiState.update { it.copy(busyKeys = it.busyKeys + key, draftValuesByKey = it.draftValuesByKey - key, errorByKey = it.errorByKey - key) }
        scope.launch {
            try {
                when (val res = client.completeProviderAuth(environmentId, provider.instanceId, flowId, callbackUrl)) {
                    is CoreValueResult.Success -> _uiState.update { it.copy(errorByKey = it.errorByKey - key) }
                    is CoreValueResult.Failure -> _uiState.update {
                        it.copy(errorByKey = it.errorByKey + (key to res.message.ifBlank { LiveProviderAuthClient.MSG_UPDATE_FAILED }))
                    }
                }
            } finally {
                _uiState.update { it.copy(busyKeys = it.busyKeys - key) }
            }
        }
    }

    fun cancelSignIn(environmentId: String, provider: ProviderAccountRecord) {
        val flowId = provider.effectiveAuthState.flowId ?: return
        val key = accountKey(environmentId, provider.instanceId)
        if (key in _uiState.value.busyKeys) return
        // Wipe any unsent drafts immediately upon cancellation.
        _uiState.update { it.copy(busyKeys = it.busyKeys + key, draftValuesByKey = it.draftValuesByKey - key, errorByKey = it.errorByKey - key) }
        scope.launch {
            try {
                when (val res = client.cancelProviderAuth(environmentId, provider.instanceId, flowId)) {
                    is CoreValueResult.Success -> _uiState.update { it.copy(errorByKey = it.errorByKey - key) }
                    is CoreValueResult.Failure -> _uiState.update {
                        it.copy(errorByKey = it.errorByKey + (key to res.message.ifBlank { LiveProviderAuthClient.MSG_UPDATE_FAILED }))
                    }
                }
            } finally {
                _uiState.update { it.copy(busyKeys = it.busyKeys - key) }
            }
        }
    }

    fun requestSignOut(environmentId: String, environmentLabel: String, provider: ProviderAccountRecord) {
        val key = accountKey(environmentId, provider.instanceId)
        if (key in _uiState.value.busyKeys) return
        _uiState.update {
            it.copy(
                pendingSignOut = ProviderSignOutTarget(
                    environmentId = environmentId,
                    environmentLabel = environmentLabel,
                    instanceId = provider.instanceId,
                    displayName = provider.displayName,
                ),
            )
        }
    }

    fun cancelSignOut() {
        _uiState.update { it.copy(pendingSignOut = null) }
    }

    fun confirmSignOut() {
        val target = _uiState.value.pendingSignOut ?: return
        val key = accountKey(target.environmentId, target.instanceId)
        if (key in _uiState.value.busyKeys) return
        _uiState.update {
            it.copy(pendingSignOut = null, busyKeys = it.busyKeys + key, errorByKey = it.errorByKey - key)
        }
        scope.launch {
            try {
                when (val res = client.logoutProviderAuth(target.environmentId, target.instanceId)) {
                    is CoreValueResult.Success -> _uiState.update {
                        it.copy(
                            draftValuesByKey = it.draftValuesByKey - key,
                            revealedEmailKeys = it.revealedEmailKeys - key,
                            errorByKey = it.errorByKey - key,
                        )
                    }
                    is CoreValueResult.Failure -> _uiState.update {
                        it.copy(errorByKey = it.errorByKey + (key to res.message.ifBlank { LiveProviderAuthClient.MSG_UPDATE_FAILED }))
                    }
                }
            } finally {
                _uiState.update { it.copy(busyKeys = it.busyKeys - key) }
            }
        }
    }

    fun refreshEnvironment(environmentId: String) {
        if (environmentId in _uiState.value.refreshingEnvs) return
        _uiState.update { it.copy(refreshingEnvs = it.refreshingEnvs + environmentId, envErrorById = it.envErrorById - environmentId) }
        scope.launch {
            try {
                when (val res = client.refreshProviders(environmentId, refreshModels = true)) {
                    is CoreValueResult.Success -> _uiState.update { it.copy(envErrorById = it.envErrorById - environmentId) }
                    is CoreValueResult.Failure -> _uiState.update {
                        it.copy(envErrorById = it.envErrorById + (environmentId to res.message.ifBlank { "Could not refresh providers." }))
                    }
                }
            } finally {
                _uiState.update { it.copy(refreshingEnvs = it.refreshingEnvs - environmentId) }
            }
        }
    }

    companion object {
        const val FIELD_TERMINAL: String = "__terminal_input"
        const val FIELD_CALLBACK: String = "__callback_url"

        fun accountKey(environmentId: String, instanceId: String): String = "$environmentId::$instanceId"
    }
}
