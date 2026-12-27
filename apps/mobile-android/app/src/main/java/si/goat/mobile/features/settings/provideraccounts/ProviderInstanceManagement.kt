package si.goat.mobile.features.settings.provideraccounts

import java.util.Locale
import java.util.UUID
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.mapNotNull
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import org.json.JSONObject
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.SEPARATE_ACCOUNT_DRIVERS
import si.goat.mobile.features.threads.isDefaultProviderInstance
import si.goat.mobile.features.threads.normalizeProviderAccent
import si.goat.mobile.features.threads.providerDriverLabel

/**
 * `set_provider_instance` as the desktop app sends it (`apps/web/src/providers/providerInstance.ts` wireInstance). The computer
 * replaces the name and the on/off state with what is sent, so an edit always carries both.
 */
data class ProviderInstanceWrite(
    val instanceId: String, val driver: String, val enabled: Boolean, val displayName: String?,
    val createOnly: Boolean = false, val clientRequestId: String? = null,
) {
    fun toParams(): JSONObject = JSONObject().put("instanceId", instanceId).put("driver", driver).put("enabled", enabled)
        .apply { displayName?.let { put("displayName", it) }; if (createOnly) put("createOnly", true) }
}

/** Accounts of these drivers can be added and edited. */
internal val ProviderAccountRecord.isAccountEditable: Boolean get() = driver in SEPARATE_ACCOUNT_DRIVERS

/** The driver's first account stays; the computer refuses to delete it too. */
internal val ProviderAccountRecord.isAccountRemovable: Boolean
    get() = isAccountEditable && !isDefaultProviderInstance(driver, instanceId)

/** `codex-2`, `codex-3`, …: the first free one. Case is ignored, as the computer refuses ids that differ only in case. */
internal fun nextProviderInstanceId(records: List<ProviderAccountRecord>, driver: String, requested: Set<String> = emptySet()): String {
    val taken = (records.map { it.instanceId } + requested).mapTo(HashSet()) { it.lowercase(Locale.US) }
    return generateSequence(2) { it + 1 }.map { "$driver-$it" }.first { it.lowercase(Locale.US) !in taken }
}

/** Accounts of one driver next to each other, its first account on top, drivers in the computer's order. */
internal fun groupedProviderAccounts(records: List<ProviderAccountRecord>): List<List<ProviderAccountRecord>> =
    records.groupBy { if (it.isAccountEditable) it.driver else it.instanceId }.values
        .map { group -> group.sortedBy { !isDefaultProviderInstance(it.driver, it.instanceId) } }

/** The add or edit dialog. [record] is null while adding. */
data class ProviderAccountEditor(
    val environmentId: String,
    val environmentLabel: String,
    val driver: String,
    val record: ProviderAccountRecord? = null,
    val name: String = "",
    val accent: String? = null,
    val saving: Boolean = false,
    val error: String? = null,
    /** What the last try to add asked for. A retry writes the same account, so a lost answer never leaves a second one. */
    val asked: ProviderInstanceWrite? = null,
)

data class ProviderAccountRemoval(val environmentId: String, val environmentLabel: String, val record: ProviderAccountRecord)

data class ProviderAccountsUiState(val editor: ProviderAccountEditor? = null, val removal: ProviderAccountRemoval? = null)

/** Adding, editing and removing extra provider accounts. A new account goes straight on to its sign-in. */
class ProviderAccountsController internal constructor(
    private val client: ProviderAuthClient,
    private val auth: ProviderAuthController,
    private val scope: CoroutineScope,
) {
    private val _uiState = MutableStateFlow(ProviderAccountsUiState())
    val uiState: StateFlow<ProviderAccountsUiState> = _uiState.asStateFlow()

    /** Ids asked for, per computer, until they are listed: the next account must not get one, or it would rename the first. */
    private val requestedIds = HashMap<String, MutableSet<String>>()

    private fun records(environmentId: String) = client.environments.value[environmentId]?.providers.orEmpty()

    private fun manageable(environmentId: String) = client.environments.value[environmentId]?.canManageProviders == true

    fun openAdd(environmentId: String, environmentLabel: String, driver: String) {
        if (driver !in SEPARATE_ACCOUNT_DRIVERS || !manageable(environmentId) || records(environmentId).none { it.driver == driver }) return
        _uiState.update { it.copy(editor = ProviderAccountEditor(environmentId, environmentLabel, driver)) }
    }

    fun openEdit(environmentId: String, environmentLabel: String, record: ProviderAccountRecord) {
        if (!record.isAccountEditable || !manageable(environmentId)) return
        _uiState.update {
            it.copy(
                editor = ProviderAccountEditor(
                    environmentId, environmentLabel, record.driver, record, record.wireDisplayName.orEmpty(),
                    accent = client.pickedAccent(environmentId, record.instanceId),
                ),
            )
        }
    }

    fun changeName(name: String) = edit { it.copy(name = name.take(MAX_NAME_LENGTH), error = null) }

    fun changeAccent(accent: String?) = edit { it.copy(accent = normalizeProviderAccent(accent)) }

    /** Does nothing while a write runs: its account would appear with nobody waiting for it. */
    fun dismissEditor() = _uiState.update { if (it.editor?.saving == true) it else it.copy(editor = null) }

    private fun edit(change: (ProviderAccountEditor) -> ProviderAccountEditor) =
        _uiState.update { state -> state.copy(editor = state.editor?.let { if (it.saving) it else change(it) }) }

    fun save() {
        val editor = _uiState.value.editor?.takeUnless { it.saving } ?: return
        val name = editor.name.trim()
        val repeated = editor.asked?.takeIf { it.displayName == name.ifEmpty { null } }
        val excludedId = editor.record?.instanceId ?: repeated?.instanceId
        val others = records(editor.environmentId).filter { it.driver == editor.driver && !it.instanceId.equals(excludedId, ignoreCase = true) }
        when {
            name.isNotEmpty() && others.any { it.wireDisplayName.equals(name, ignoreCase = true) } -> edit { it.copy(error = MSG_NAME_TAKEN) }
            else -> {
                _uiState.update { it.copy(editor = editor.copy(saving = true, error = null)) }
                scope.launch { if (editor.record == null) add(editor, name) else change(editor, editor.record, name) }
            }
        }
    }

    private suspend fun add(editor: ProviderAccountEditor, name: String) {
        val environmentId = editor.environmentId
        val listed = records(environmentId)
        // Without the list, a free id cannot be told from one in use.
        if (listed.none { it.driver == editor.driver }) return fail(LiveProviderAuthClient.MSG_PROVIDER_UNAVAILABLE)
        val requested = requestedIds.getOrPut(environmentId) { HashSet() }
        requested.removeAll { id -> listed.any { it.instanceId.equals(id, ignoreCase = true) } }
        val displayName = name.ifEmpty { null }
        var write = editor.asked?.takeIf { it.displayName == displayName }
        if (write == null) editor.asked?.let { requested += it.instanceId }
        repeat(MAX_TAKEN_IDS) {
            if (write == null) {
                val id = nextProviderInstanceId(records(environmentId), editor.driver, requested)
                write = ProviderInstanceWrite(id, editor.driver, enabled = true, displayName = displayName, createOnly = true, clientRequestId = "crq-${UUID.randomUUID()}")
            }
            val attempt = checkNotNull(write)
            val id = attempt.instanceId
            requested += id
            _uiState.update { it.copy(editor = it.editor?.copy(asked = attempt)) }
            when (val result = client.setProviderInstance(environmentId, attempt)) {
                is CoreValueResult.Success -> return finishAdd(editor, id)
                is CoreValueResult.Failure -> {
                    if (result.errorCode != ProviderAuthClient.ERROR_INSTANCE_EXISTS) {
                        if (!result.isUnavailable && result.errorCode !in setOf("unknown_outcome", "outcome_unknown")) {
                            _uiState.update { it.copy(editor = it.editor?.copy(asked = null)) }
                        }
                        return fail(result.message)
                    }
                    write = null
                }
            }
        }
        _uiState.update { it.copy(editor = it.editor?.copy(asked = null)) }
        fail(MSG_SAVE_FAILED)
    }

    private suspend fun finishAdd(editor: ProviderAccountEditor, id: String) {
        val environmentId = editor.environmentId
        // Also without a colour: an account that had this id before may have left one, or an error on its row.
        client.pickAccent(environmentId, id, editor.accent)
        auth.clearAccountError(environmentId, id)
        _uiState.update { it.copy(editor = null) }
        val ready = withTimeoutOrNull(SIGN_IN_WAIT_MS) {
            client.environments.mapNotNull { environments ->
                environments[environmentId]?.providers?.firstOrNull { it.instanceId == id && it.canUseAuth && it.canAuthenticate }
            }.first()
        }
        if (ready == null) auth.reportEnvironmentError(environmentId, MSG_SIGN_IN_LATER) else if (!ready.isSignedIn) auth.chooseSignIn(environmentId, ready)
    }

    private suspend fun change(editor: ProviderAccountEditor, record: ProviderAccountRecord, name: String) {
        // The list can have moved on while the dialog was open; the on/off state must be the current one.
        val current = records(editor.environmentId).firstOrNull { it.instanceId == record.instanceId } ?: return fail(LiveProviderAuthClient.MSG_PROVIDER_UNAVAILABLE)
        if (name != record.wireDisplayName.orEmpty()) {
            val result = client.setProviderInstance(
                editor.environmentId, ProviderInstanceWrite(current.instanceId, current.driver, current.enabled, name.ifEmpty { null }),
            )
            if (result is CoreValueResult.Failure) return fail(result.message)
        }
        if (editor.accent != client.pickedAccent(editor.environmentId, record.instanceId)) client.pickAccent(editor.environmentId, record.instanceId, editor.accent)
        _uiState.update { it.copy(editor = null) }
    }

    private fun fail(message: String) =
        _uiState.update { it.copy(editor = it.editor?.copy(saving = false, error = message.ifBlank { MSG_SAVE_FAILED })) }

    fun requestRemove(environmentId: String, environmentLabel: String, record: ProviderAccountRecord) {
        if (!record.isAccountRemovable || !manageable(environmentId)) return
        _uiState.update { it.copy(removal = ProviderAccountRemoval(environmentId, environmentLabel, record)) }
    }

    fun cancelRemove() = _uiState.update { it.copy(removal = null) }

    fun confirmRemove() {
        val removal = _uiState.value.removal ?: return
        val instanceId = removal.record.instanceId
        _uiState.update { it.copy(removal = null) }
        auth.runAccountChange(removal.environmentId, instanceId) {
            client.deleteProviderInstance(removal.environmentId, instanceId).also {
                if (it is CoreValueResult.Success) client.pickAccent(removal.environmentId, instanceId, null)
            }
        }
    }

    companion object {
        const val MSG_NAME_TAKEN: String = "Another account already has this name."
        const val MSG_SAVE_FAILED: String = "Could not save the account."
        const val MSG_SIGN_IN_LATER: String = "The account was added. Sign in to it from the list when it is ready."
        const val SIGN_IN_WAIT_MS: Long = 15_000L
        private const val MAX_NAME_LENGTH = 80

        /** Ids other devices took first that one add goes past. */
        private const val MAX_TAKEN_IDS = 16
    }
}

/** "Codex on Mac Studio": which provider and computer the dialog is about. */
internal fun ProviderAccountEditor.place(): String = "${providerDriverLabel(driver)} · $environmentLabel"
