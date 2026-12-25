package si.goat.mobile.features.settings

import android.content.Context
import android.content.SharedPreferences
import org.json.JSONObject
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.settings.notifications.SettingsPreviewSuppression
import si.goat.mobile.features.settings.pages.ServerControlsWireCodec
import si.goat.mobile.features.settings.pages.SettingsControlIds

/**
 * Persistent device-local preferences store for [LiveSettingsSuiteService] (`S1-P1-14`).
 * Mirrors `toggles`, `choices`, `steps`, and `texts` into a dedicated [SharedPreferences] file
 * (`goat2_settings_local_prefs`) so device-local settings (text size, PR routing, grouping,
 * thread behavior, checklist dismissal, etc.) survive app restarts while falling back cleanly
 * to an in-memory map when no Android [Context] is attached in pure JVM tests.
 */
internal class SettingsLocalPrefsStore(
    private val contextProvider: () -> Context?,
) {
    private val lock = Any()
    private val toggles = LinkedHashMap<String, Boolean>()
    private val choices = LinkedHashMap<String, Int>()
    private val steps = LinkedHashMap<String, Int>()
    private val texts = LinkedHashMap<String, String>()
    private var hydratedFromPrefs: SharedPreferences? = null

    private fun resolvePrefsLocked(): SharedPreferences? {
        val ctx = contextProvider() ?: return null
        val prefs = runCatching {
            (ctx.applicationContext ?: ctx).getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        }.getOrNull() ?: return null
        if (hydratedFromPrefs !== prefs) {
            hydratedFromPrefs = prefs
            hydrateLocked(prefs)
        }
        return prefs
    }

    private fun hydrateLocked(prefs: SharedPreferences) {
        val raw = prefs.getString(KEY_BLOB, null)?.takeIf { it.isNotBlank() } ?: return
        val root = runCatching { JSONObject(raw) }.getOrNull() ?: return
        root.optJSONObject("toggles")?.let { obj ->
            val keys = obj.keys()
            while (keys.hasNext()) {
                val k = keys.next()
                if (!toggles.containsKey(k)) toggles[k] = obj.optBoolean(k)
            }
        }
        root.optJSONObject("choices")?.let { obj ->
            val keys = obj.keys()
            while (keys.hasNext()) {
                val k = keys.next()
                if (!choices.containsKey(k)) choices[k] = obj.optInt(k)
            }
        }
        root.optJSONObject("steps")?.let { obj ->
            val keys = obj.keys()
            while (keys.hasNext()) {
                val k = keys.next()
                if (!steps.containsKey(k)) steps[k] = obj.optInt(k)
            }
        }
        root.optJSONObject("texts")?.let { obj ->
            val keys = obj.keys()
            while (keys.hasNext()) {
                val k = keys.next()
                if (!texts.containsKey(k)) texts[k] = obj.optString(k)
            }
        }
    }

    private fun persistLocked(prefs: SharedPreferences?) {
        if (prefs == null) return
        val root = JSONObject().apply {
            put("toggles", JSONObject().apply { toggles.forEach { (k, v) -> put(k, v) } })
            put("choices", JSONObject().apply { choices.forEach { (k, v) -> put(k, v) } })
            put("steps", JSONObject().apply { steps.forEach { (k, v) -> put(k, v) } })
            put("texts", JSONObject().apply { texts.forEach { (k, v) -> put(k, v) } })
        }
        runCatching { prefs.edit().putString(KEY_BLOB, root.toString()).apply() }
    }

    fun putToggle(id: String, value: Boolean) = synchronized(lock) {
        val prefs = resolvePrefsLocked()
        toggles[id] = value
        persistLocked(prefs)
    }

    fun putChoice(id: String, index: Int) = synchronized(lock) {
        val prefs = resolvePrefsLocked()
        choices[id] = index
        persistLocked(prefs)
    }

    /** Removes a choice that now lives elsewhere. */
    fun removeChoice(id: String) = synchronized(lock) {
        val prefs = resolvePrefsLocked()
        if (choices.remove(id) != null) persistLocked(prefs)
    }

    fun putStep(id: String, value: Int) = synchronized(lock) {
        val prefs = resolvePrefsLocked()
        steps[id] = value
        persistLocked(prefs)
    }

    fun putText(id: String, text: String) = synchronized(lock) {
        val prefs = resolvePrefsLocked()
        texts[id] = text
        persistLocked(prefs)
    }

    fun snapshot(): Triple<Map<String, Boolean>, Map<String, Int>, Map<String, Int>> = synchronized(lock) {
        resolvePrefsLocked()
        Triple(HashMap(toggles), HashMap(choices), HashMap(steps))
    }

    companion object {
        const val PREFS_NAME = "goat2_settings_local_prefs"
        private const val KEY_BLOB = "blob_v1"
    }
}

/**
 * Desktop/web-only toggle refusals (`S1-P1-14`): prevents mobile from silently writing desktop-owned
 * server controls into volatile local maps or faking persistence.
 */
internal fun desktopOnlyToggleMessageImpl(id: String): String? = when (id) {
    SettingsControlIds.THREAD_RESUME_LIMITS -> "Auto-resuming threads after usage limits is managed on GOAT Desktop."
    SettingsControlIds.THREAD_SNOOZE -> "Snoozing limited threads is managed on GOAT Desktop."
    SettingsControlIds.THREAD_AUTO_SETTLE_MERGED -> "Auto-settling merged threads is managed on GOAT Desktop."
    SettingsControlIds.THREAD_AUTO_SETTLE_INACTIVE -> "Auto-settling inactive threads is managed on GOAT Desktop."
    SettingsControlIds.SERVER_PULL -> "Automatically pulling the default branch is managed on GOAT desktop or web."
    SettingsControlIds.SERVER_CREDITS -> "Removing agent credits when merging is managed on GOAT desktop or web."
    SettingsControlIds.SERVER_USAGE -> "Sharing usage data is managed on GOAT desktop or web."
    SettingsControlIds.SERVER_AWAKE -> "Keep awake while agents work is managed on GOAT Desktop."
    SettingsControlIds.SERVER_UPDATES -> "Automatic server updates are managed on GOAT Desktop."
    SettingsControlIds.SERVER_CUA_STRICT_INPUT_GUARDS -> ServerControlsWireCodec.STRICT_INPUT_GUARDS_READ_ONLY_ERROR
    SettingsControlIds.GOAT_BOT_AUTO_WORKER -> "Auto-worker settings are managed on GOAT Desktop."
    else -> null
}

/**
 * Desktop/web-only choice refusals (`S1-P1-14`): prevents `SERVER_SUBMODULES` snap-back and stops
 * desktop-managed choice controls from writing into volatile local maps.
 */
internal fun desktopOnlyChooseMessageImpl(id: String): String? = when (id) {
    SettingsControlIds.SERVER_WORKSPACE -> "Default workspace for new threads is managed on GOAT desktop or web."
    SettingsControlIds.SERVER_SUBMODULES -> "Worktree submodules behavior is managed on GOAT desktop or web."
    SettingsControlIds.SERVER_PERMISSIONS -> "Default permissions for new threads are managed on GOAT desktop or web."
    SettingsControlIds.SERVER_STREAMING -> "Response streaming is managed on GOAT desktop or web."
    else -> null
}

/**
 * Shared read-before-write helper for ALL host `update_settings.notifications` mutations (`S1-P0-13`).
 * Rust `update_settings` replaces the entire `HostNotificationSettings` struct, so every write
 * (`hidePreviews`, `quietHours`, `muteExemptNeedsYou`, `phoneOnlyWhenAway`, `turnCompleteMode`,
 * `heldEscalationSecs`, `agentScope`) MUST hydrate live host settings first and fail closed when
 * unavailable, never clobbering existing host notification settings.
 */
internal suspend fun LiveSettingsSuiteService.applyHostNotificationsPatchImpl(
    envId: String?,
    patch: JSONObject,
    afterCommit: (suspend (targetEnv: String, normalized: JSONObject) -> Unit)? = null,
): M4CResult<SettingsSuiteSnapshot> {
    val targetEnv = envId?.trim().orEmpty()
    if (targetEnv.isEmpty() || !runtime.isDirectlyConnected(targetEnv)) {
        return M4CResult.Failure(M4CServiceError.Offline("No paired machine connected."))
    }
    val hostSettings = ensureLiveHostSettings(targetEnv)
        ?: return M4CResult.Failure(M4CServiceError.Offline("The computer did not return notification settings."))
    if (settingsStore is UnavailableSettingsStore) {
        return M4CResult.Failure(M4CServiceError.Offline("Native settings are unavailable."))
    }
    val merged = RustWave2SettingsAdapter.previewMergedNotificationsJson(
        currentHostNotificationsJson(targetEnv),
        patch,
    )
    return when (val res = runtime.performCanonicalRpc(targetEnv, "update_settings", JSONObject().put("notifications", merged), freshCid())) {
        is CoreValueResult.Failure -> res.toM4c()
        is CoreValueResult.Success -> {
            val root = runCatching { JSONObject(res.value) }.getOrNull()
            val settingsObj = root?.optJSONObject("settings") ?: root
            val confirmedNotif = settingsObj?.optJSONObject("notifications")
            val normalized = confirmedNotif?.let(::normalizeHostNotificationsJsonForHydration)
                ?: normalizeHostNotificationsJsonForHydration(merged)
            runCatching { settingsStore.mergeNotificationPreferencesJson(targetEnv, normalized.toString()) }
            SettingsPreviewSuppression.record(targetEnv, normalized.optBoolean("hidePreviews", false))
            // Keep pre-update frame identity recorded so loadSnapshot() doesn't overwrite with stale cache.
            hostSettings.optJSONObject("notifications")?.let { beta17.lastHostNotifsObjByEnv[targetEnv] = it }
            afterCommit?.invoke(targetEnv, normalized)
            loadSnapshot()
        }
    }
}
