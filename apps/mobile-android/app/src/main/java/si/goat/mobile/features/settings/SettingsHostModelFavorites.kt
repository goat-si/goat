package si.goat.mobile.features.settings

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject

/**
 * Validation errors for `#6344` host-synced model favorites (`crates/goat2-contracts/src/settings.rs`,
 * matching iOS `HostModelFavoriteValidationError` @ `5ba3d66d99`).
 */
sealed class HostModelFavoriteValidationError(message: String) : IllegalArgumentException(message) {
    data object InvalidProviderInstanceId :
        HostModelFavoriteValidationError("Invalid provider instance identifier.")

    data object InvalidModelId :
        HostModelFavoriteValidationError("Invalid model identifier.")

    data object TooManyChanges :
        HostModelFavoriteValidationError("Too many favorite model changes in a single request.")

    data object ExceedsFavoriteLimit :
        HostModelFavoriteValidationError("You can star at most ${HostModelFavorite.MAX_COUNT} favorite models.")
}

/**
 * One starred model synced with `HostSettings.modelFavorites` (PR `#6344` / `goat-si/goat#6330`).
 */
data class HostModelFavorite(
    val provider: String,
    val model: String,
) {
    val id: String get() = "$provider::$model"

    fun toJson(): JSONObject = JSONObject()
        .put("provider", provider)
        .put("model", model)

    companion object {
        const val MAX_COUNT = 256
        const val MAX_PROVIDER_CHARS = 64
        const val MAX_MODEL_CHARS = 256

        /** Mirrors Rust `provider_order::is_instance_id`: ASCII letter followed by ASCII letters, digits, `_`, or `-`, <= 64 chars. */
        fun isValidProviderInstanceId(id: String): Boolean {
            if (id.isEmpty() || id.length > MAX_PROVIDER_CHARS) return false
            val first = id[0]
            if (first !in 'A'..'Z' && first !in 'a'..'z') return false
            for (i in 1 until id.length) {
                val c = id[i]
                val ok = (c in 'A'..'Z') || (c in 'a'..'z') || (c in '0'..'9') || c == '_' || c == '-'
                if (!ok) return false
            }
            return true
        }

        /** Mirrors Rust `model_favorites::is_valid`: trimmed, non-empty, <= 256 Unicode scalar chars, zero control chars. */
        fun isValidModelId(id: String): Boolean {
            if (id.isEmpty() || id.trim() != id) return false
            if (id.codePointCount(0, id.length) > MAX_MODEL_CHARS) return false
            var index = 0
            while (index < id.length) {
                val cp = id.codePointAt(index)
                if (cp <= 0x1F || (cp in 0x7F..0x9F)) return false
                index += Character.charCount(cp)
            }
            return true
        }

        fun validateChange(change: HostModelFavoriteChange) {
            if (!isValidProviderInstanceId(change.provider)) {
                throw HostModelFavoriteValidationError.InvalidProviderInstanceId
            }
            if (!isValidModelId(change.model)) {
                throw HostModelFavoriteValidationError.InvalidModelId
            }
        }

        /**
         * Applies ordered star/unstar changes matching Rust `crates/goat2-contracts/src/settings.rs`:
         * - Star appends at end unless already present (repeat star keeps existing position).
         * - Unstar removes the matching entry.
         * - Refuses any change list > 256 or any final list > 256 favorites without mutating.
         */
        fun applyChanges(
            changes: List<HostModelFavoriteChange>,
            current: List<HostModelFavorite>,
        ): Result<List<HostModelFavorite>> = runCatching {
            if (changes.size > MAX_COUNT) throw HostModelFavoriteValidationError.TooManyChanges
            changes.forEach(::validateChange)
            val next = ArrayList(current)
            for (change in changes) {
                val entry = HostModelFavorite(change.provider, change.model)
                if (change.favorite) {
                    if (entry !in next) next.add(entry)
                } else {
                    next.removeAll { it == entry }
                }
            }
            if (next.size > MAX_COUNT) throw HostModelFavoriteValidationError.ExceedsFavoriteLimit
            next.toList()
        }

        /**
         * Parses valid `HostSettings.modelFavorites` array entries from a raw JSON array, skipping
         * non-object or malformed elements to match Rust `model_favorites::deserialize_file`.
         */
        fun parseList(raw: JSONArray?): List<HostModelFavorite>? {
            if (raw == null) return null
            val seen = HashSet<HostModelFavorite>()
            val result = ArrayList<HostModelFavorite>(minOf(raw.length(), MAX_COUNT))
            for (i in 0 until raw.length()) {
                val obj = raw.optJSONObject(i) ?: continue
                val provider = obj.opt("provider") as? String ?: continue
                val model = obj.opt("model") as? String ?: continue
                if (!isValidProviderInstanceId(provider) || !isValidModelId(model)) continue
                val fav = HostModelFavorite(provider, model)
                if (seen.add(fav)) {
                    result.add(fav)
                    if (result.size >= MAX_COUNT) break
                }
            }
            return result
        }
    }
}

/** One star (`favorite = true`) or unstar (`false`) mutation in `update_settings.setModelFavorites`. */
data class HostModelFavoriteChange(
    val provider: String,
    val model: String,
    val favorite: Boolean,
) {
    fun toWireJson(): JSONObject = JSONObject()
        .put("provider", provider)
        .put("model", model)
        .put("favorite", favorite)
}

/** Displayable model option offered in Settings > Thread behavior > Favorite models. */
data class HostModelFavoriteOption(
    val provider: String,
    val providerLabel: String,
    val model: String,
    val displayName: String,
) {
    val id: String get() = "$provider::$model"
}

/** Snapshot loaded for a connected environment's model favorites. */
data class HostModelFavoritesSnapshot(
    val environmentId: String,
    val environmentLabel: String,
    val canWrite: Boolean,
    val favorites: List<HostModelFavorite>,
    val availableModels: List<HostModelFavoriteOption>,
)

/**
 * Beta 17 Settings service seam for `B18-SET-02` (`#6344` host-synced `modelFavorites`).
 * Implemented by both [LiveSettingsSuiteService] and [PreviewSettingsSuiteService].
 */
interface SettingsBeta17Service {
    suspend fun loadHostModelFavorites(environmentId: String? = null): M4CResult<HostModelFavoritesSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("loadHostModelFavorites"))

    suspend fun updateHostModelFavorites(
        environmentId: String,
        changes: List<HostModelFavoriteChange>,
    ): M4CResult<List<HostModelFavorite>> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("updateHostModelFavorites"))
}

data class SettingsModelFavoritesUiState(
    val snapshot: HostModelFavoritesSnapshot? = null,
    val isLoading: Boolean = false,
    val isSaving: Boolean = false,
    val errorMessage: String? = null,
)

/**
 * Controller for Settings > Favorite models (`#6344`, matching iOS `SettingsModelFavoritesViewModel` @ `5ba3d66d99`).
 * Enforces:
 * - `loadGeneration` fencing on BOTH `load()` and `toggleFavorite()` so stale loads never overwrite optimistic/confirmed stars.
 * - `pendingReloadAfterSave` so reloads requested mid-save run cleanly once the save settles.
 * - `targetEnvId` pinning so switching environments/scopes mid-save never writes or commits into the wrong host.
 * - Optimistic 256-cap validation and rollback on RPC refusal.
 * - Read-only (`!canWrite`) guard.
 */
class SettingsModelFavoritesController(
    private val service: SettingsSuiteService,
    private val scope: CoroutineScope,
) {
    private val beta17Service: SettingsBeta17Service?
        get() = LiveSettingsBeta17Registry.resolveBeta17Service(service)
    private val _state = MutableStateFlow(SettingsModelFavoritesUiState())
    val state: StateFlow<SettingsModelFavoritesUiState> = _state.asStateFlow()

    private var loadGeneration: Long = 0L
    private var pendingReloadAfterSave: Boolean = false
    private var pendingReloadEnvId: String? = null

    fun favorites(): List<HostModelFavorite> = _state.value.snapshot?.favorites.orEmpty()

    fun isFavorite(provider: String, model: String): Boolean =
        favorites().any { it.provider == provider && it.model == model }

    fun displayOptions(snapshot: HostModelFavoritesSnapshot? = _state.value.snapshot): List<HostModelFavoriteOption> {
        val snap = snapshot ?: return emptyList()
        val seen = HashSet<String>()
        val options = ArrayList<HostModelFavoriteOption>(snap.availableModels.size + snap.favorites.size)
        for (option in snap.availableModels) {
            if (seen.add(option.id)) options.add(option)
        }
        // Include host-saved favorites even if the provider catalog hasn't listed them yet.
        for (fav in snap.favorites) {
            if (seen.add(fav.id)) {
                options.add(
                    HostModelFavoriteOption(
                        provider = fav.provider,
                        providerLabel = fav.provider,
                        model = fav.model,
                        displayName = fav.model,
                    ),
                )
            }
        }
        return options
    }

    fun load(environmentId: String? = null) {
        if (_state.value.isSaving) {
            pendingReloadAfterSave = true
            pendingReloadEnvId = environmentId
            return
        }
        val svc = beta17Service ?: return
        val gen = ++loadGeneration
        _state.update { it.copy(isLoading = true) }
        scope.launch {
            try {
                when (val res = svc.loadHostModelFavorites(environmentId)) {
                    is M4CResult.Success -> {
                        if (!_state.value.isSaving && loadGeneration == gen) {
                            _state.update {
                                it.copy(
                                    snapshot = res.value,
                                    isLoading = false,
                                    errorMessage = null,
                                )
                            }
                        }
                    }
                    is M4CResult.Failure -> {
                        if (!_state.value.isSaving && loadGeneration == gen) {
                            _state.update {
                                it.copy(
                                    snapshot = null,
                                    isLoading = false,
                                )
                            }
                        }
                    }
                }
            } finally {
                if (loadGeneration == gen) {
                    _state.update { it.copy(isLoading = false) }
                }
            }
        }
    }

    fun toggleFavorite(provider: String, model: String) {
        val current = _state.value.snapshot ?: return
        if (!current.canWrite || _state.value.isSaving) return
        val svc = beta17Service ?: return
        val targetEnvId = current.environmentId
        val expectedGen = ++loadGeneration
        val nextFavorite = !isFavorite(provider, model)
        val change = HostModelFavoriteChange(provider, model, nextFavorite)
        val previous = current.favorites
        val optimisticResult = HostModelFavorite.applyChanges(listOf(change), previous)
        val optimistic = optimisticResult.getOrElse { err ->
            _state.update { it.copy(errorMessage = err.message ?: DEFAULT_NOT_SAVED_ERROR) }
            return
        }
        _state.update {
            it.copy(
                snapshot = current.copy(favorites = optimistic),
                isLoading = false,
                isSaving = true,
                errorMessage = null,
            )
        }
        scope.launch {
            try {
                when (val res = svc.updateHostModelFavorites(targetEnvId, listOf(change))) {
                    is M4CResult.Success -> {
                        if (_state.value.snapshot?.environmentId == targetEnvId && loadGeneration == expectedGen) {
                            _state.update { latest ->
                                latest.copy(
                                    snapshot = latest.snapshot?.copy(favorites = res.value),
                                    errorMessage = null,
                                )
                            }
                        }
                    }
                    is M4CResult.Failure -> {
                        if (_state.value.snapshot?.environmentId == targetEnvId && loadGeneration == expectedGen) {
                            val msg = res.error.message.trim().ifEmpty { DEFAULT_NOT_SAVED_ERROR }
                            _state.update { latest ->
                                latest.copy(
                                    snapshot = latest.snapshot?.copy(favorites = previous),
                                    errorMessage = msg,
                                )
                            }
                        }
                    }
                }
            } finally {
                _state.update { it.copy(isSaving = false) }
                if (pendingReloadAfterSave) {
                    val reloadEnv = pendingReloadEnvId
                    pendingReloadAfterSave = false
                    pendingReloadEnvId = null
                    load(reloadEnv)
                }
            }
        }
    }

    companion object {
        const val DEFAULT_NOT_SAVED_ERROR = "The computer did not save the setting."
    }
}

/** In-memory preview backing for [PreviewSettingsSuiteService] Beta 17 model favorites. */
internal class PreviewHostModelFavoritesStore {
    private val favoritesByEnv = LinkedHashMap<String, List<HostModelFavorite>>()

    fun load(snapshot: SettingsSuiteSnapshot, environmentId: String?): M4CResult<HostModelFavoritesSnapshot> {
        val target = snapshot.environments.firstOrNull { env ->
            env.connected && (environmentId.isNullOrBlank() || env.id == environmentId)
        } ?: return M4CResult.Failure(M4CServiceError.Offline("No connected computer is available."))
        val options = listOf(
            HostModelFavoriteOption("codex", "Codex", "gpt-5.4", "GPT-5.4"),
            HostModelFavoriteOption("claudeAgent", "Claude", "claude-sonnet-4-6", "Claude Sonnet 4.6"),
            HostModelFavoriteOption("antigravity", "Antigravity", "gemini-4-neon", "Gemini 4 Neon"),
        )
        val current = favoritesByEnv.getOrPut(target.id) {
            listOf(HostModelFavorite("codex", "gpt-5.4"))
        }
        return M4CResult.Success(
            HostModelFavoritesSnapshot(
                environmentId = target.id,
                environmentLabel = target.label,
                canWrite = target.settingsWrite,
                favorites = current,
                availableModels = options,
            ),
        )
    }

    fun update(environmentId: String, changes: List<HostModelFavoriteChange>): M4CResult<List<HostModelFavorite>> {
        if (environmentId.isBlank()) {
            return M4CResult.Failure(M4CServiceError.Offline("No connected computer is available."))
        }
        val existing = favoritesByEnv[environmentId].orEmpty()
        val next = HostModelFavorite.applyChanges(changes, existing).getOrElse { err ->
            return M4CResult.Failure(M4CServiceError.ValidationFailed(err.message ?: "Invalid favorite model change."))
        }
        favoritesByEnv[environmentId] = next
        return M4CResult.Success(next)
    }
}
