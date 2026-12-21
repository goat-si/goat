package si.goat.mobile.features.threads.detail

import android.content.Context
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.features.settings.HostModelFavorite
import si.goat.mobile.features.settings.HostModelFavoriteChange
import si.goat.mobile.features.threads.ComposerModelOption
import java.util.Locale

/**
 * Persists model-picker favorites and hidden models locally and synchronizes host-confirmed
 * `(provider, model)` favorites (`PR #6344`) per paired environment with a union composer mirror
 * (matching iOS `HostModelFavoritesStore` @ `5ba3d66d99`), so saving Environment B's favorites
 * never erases Environment A's starred models.
 */
internal object ModelPickerFavoritesStore {
    private const val PREFS_NAME = "goat2_model_picker_prefs"
    private const val KEY_FAVORITE_MODEL_IDS = "favorite_model_ids"
    private const val KEY_HIDDEN_MODEL_IDS = "hidden_model_ids"
    private const val KEY_HOST_FAVORITES_BY_ENV = "host_model_favorites_v1"

    private val lock = Any()

    @Volatile
    private var memoryFavorites: Set<String>? = null

    @Volatile
    private var memoryHidden: Set<String>? = null

    @Volatile
    private var memoryHostByEnv: MutableMap<String, List<HostModelFavorite>>? = null

    @Volatile
    private var hostFavoriteSyncHandler: ((HostModelFavoriteChange) -> Unit)? = null

    private val _favoritesFlow = MutableStateFlow<Set<String>>(emptySet())
    val favoritesFlow: StateFlow<Set<String>> = _favoritesFlow.asStateFlow()

    private val _hostFavoritesByEnvFlow = MutableStateFlow<Map<String, List<HostModelFavorite>>>(emptyMap())
    val hostFavoritesByEnvFlow: StateFlow<Map<String, List<HostModelFavorite>>> = _hostFavoritesByEnvFlow.asStateFlow()

    fun setHostFavoriteSyncHandler(handler: ((HostModelFavoriteChange) -> Unit)?) {
        hostFavoriteSyncHandler = handler
    }

    internal fun setHostFavoriteSyncHandlerForTesting(handler: ((HostModelFavoriteChange) -> Unit)?) {
        hostFavoriteSyncHandler = handler
    }

    private fun readSet(context: Context?, key: String): Set<String> = runCatching {
        context?.applicationContext
            ?.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            ?.getStringSet(key, null)
            ?.toSet()
    }.getOrNull() ?: emptySet()

    private fun writeSet(context: Context?, key: String, next: Set<String>) {
        runCatching {
            context?.applicationContext
                ?.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
                ?.edit()
                ?.putStringSet(key, next.toSet())
                ?.apply()
        }
    }

    private fun readHostMapLocked(context: Context?): MutableMap<String, List<HostModelFavorite>> {
        memoryHostByEnv?.let { return it }
        val loaded = LinkedHashMap<String, List<HostModelFavorite>>()
        runCatching {
            val raw = context?.applicationContext
                ?.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
                ?.getString(KEY_HOST_FAVORITES_BY_ENV, null)
                ?.takeIf { it.isNotBlank() }
                ?: return@runCatching
            val obj = JSONObject(raw)
            val keys = obj.keys()
            while (keys.hasNext()) {
                val envId = keys.next()
                val parsed = HostModelFavorite.parseList(obj.optJSONArray(envId)) ?: emptyList()
                loaded[envId] = parsed
            }
        }
        memoryHostByEnv = loaded
        _hostFavoritesByEnvFlow.value = loaded.toMap()
        return loaded
    }

    private fun persistHostMapLocked(context: Context?, all: Map<String, List<HostModelFavorite>>) {
        val root = JSONObject()
        for ((envId, list) in all) {
            val arr = JSONArray()
            list.take(HostModelFavorite.MAX_COUNT).forEach { arr.put(it.toJson()) }
            root.put(envId, arr)
        }
        runCatching {
            context?.applicationContext
                ?.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
                ?.edit()
                ?.putString(KEY_HOST_FAVORITES_BY_ENV, root.toString())
                ?.apply()
        }
    }

    /**
     * Mirrors the union of all paired environments' host favorites (`"$provider::$model"`) into the
     * composer favorites set so saving Environment B never erases Environment A's starred models.
     */
    private fun mirrorUnionToComposerLocked(context: Context?, all: Map<String, List<HostModelFavorite>>) {
        val unionIds = LinkedHashSet<String>()
        for (list in all.values) {
            for (fav in list) {
                unionIds.add(fav.id)
            }
        }
        val frozen = unionIds.toSet()
        memoryFavorites = frozen
        _favoritesFlow.value = frozen
        writeSet(context, KEY_FAVORITE_MODEL_IDS, frozen)
    }

    fun loadForEnvironment(context: Context?, environmentId: String): List<HostModelFavorite> {
        val env = environmentId.trim()
        if (env.isEmpty()) return emptyList()
        return synchronized(lock) {
            readHostMapLocked(context)[env].orEmpty()
        }
    }

    fun saveForEnvironment(
        context: Context?,
        environmentId: String,
        favorites: List<HostModelFavorite>,
    ) {
        val env = environmentId.trim()
        if (env.isEmpty()) return
        val sanitized = LinkedHashSet<HostModelFavorite>()
        for (fav in favorites) {
            if (HostModelFavorite.isValidProviderInstanceId(fav.provider) && HostModelFavorite.isValidModelId(fav.model)) {
                sanitized.add(fav)
                if (sanitized.size >= HostModelFavorite.MAX_COUNT) break
            }
        }
        synchronized(lock) {
            val all = readHostMapLocked(context)
            all[env] = sanitized.toList()
            _hostFavoritesByEnvFlow.value = all.toMap()
            persistHostMapLocked(context, all)
            mirrorUnionToComposerLocked(context, all)
        }
    }

    fun load(context: Context): Set<String> = synchronized(lock) {
        val resolved = memoryFavorites ?: readSet(context, KEY_FAVORITE_MODEL_IDS).also { memoryFavorites = it }
        if (_favoritesFlow.value != resolved) _favoritesFlow.value = resolved
        resolved
    }

    fun save(context: Context, next: Set<String>) = synchronized(lock) {
        val frozen = next.toSet()
        memoryFavorites = frozen
        _favoritesFlow.value = frozen
        writeSet(context, KEY_FAVORITE_MODEL_IDS, frozen)
    }

    fun loadHidden(context: Context): Set<String> = synchronized(lock) {
        memoryHidden ?: readSet(context, KEY_HIDDEN_MODEL_IDS).also { memoryHidden = it }
    }

    fun saveHidden(context: Context, next: Set<String>) = synchronized(lock) {
        val frozen = next.toSet()
        memoryHidden = frozen
        writeSet(context, KEY_HIDDEN_MODEL_IDS, frozen)
    }

    /**
     * Toggles a model star in [picker], persists to local composer storage, and dispatches a
     * canonical [HostModelFavoriteChange] to the attached live host sync handler when valid.
     */
    fun toggleAndSync(
        context: Context,
        picker: ModelPickerState,
        models: List<ComposerModelOption>,
        modelKey: String,
    ): ModelPickerState {
        val matched = models.firstOrNull { it.selectionKey == modelKey || it.id == modelKey }
        val next = if (matched != null) picker.toggleFavorite(matched) else picker.toggleFavorite(modelKey)
        save(context, next.favoriteModelIds)
        resolveFavoriteChange(matched, modelKey, next)?.let { change ->
            hostFavoriteSyncHandler?.invoke(change)
        }
        return next
    }

    private fun resolveFavoriteChange(
        matched: ComposerModelOption?,
        modelKey: String,
        next: ModelPickerState,
    ): HostModelFavoriteChange? {
        val provider: String
        val model: String
        val isNowFavorite: Boolean
        if (matched != null) {
            provider = matched.providerInstanceId?.trim()?.takeIf { it.isNotEmpty() }
                ?: matched.provider.trim().lowercase(Locale.US)
            model = matched.id.trim()
            isNowFavorite = next.isFavorite(matched)
        } else if (modelKey.contains("::")) {
            provider = modelKey.substringBefore("::").trim()
            model = modelKey.substringAfter("::").trim()
            isNowFavorite = next.isFavorite(modelKey)
        } else {
            return null
        }
        if (!HostModelFavorite.isValidProviderInstanceId(provider) || !HostModelFavorite.isValidModelId(model)) {
            return null
        }
        return HostModelFavoriteChange(provider = provider, model = model, favorite = isNowFavorite)
    }

    internal fun resetForTesting(context: Context? = null) = synchronized(lock) {
        memoryFavorites = null
        memoryHidden = null
        memoryHostByEnv = null
        hostFavoriteSyncHandler = null
        _favoritesFlow.value = emptySet()
        _hostFavoritesByEnvFlow.value = emptyMap()
        runCatching {
            context?.applicationContext
                ?.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
                ?.edit()
                ?.clear()
                ?.apply()
        }
    }
}
