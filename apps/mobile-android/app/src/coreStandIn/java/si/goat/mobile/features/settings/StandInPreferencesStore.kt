package si.goat.mobile.features.settings

import org.json.JSONObject

internal object StandInPreferencesStore {
    private const val MAX_JSON_BYTES = 64 * 1024
    private const val MAX_MACHINE_ID_BYTES = 128
    private const val MAX_LOCALE_BYTES = 32

    class FallbackPreferencesStoreBinding(rawJson: String?) : RustPreferencesStoreBinding {
        private val lock = Any()
        private var current = RustClientPreferences()
        private var rev = 0L

        init {
            // Mirrors Rust `PreferencesStore::from_json`: creates default store and applies patch (rev=1 if non-default).
            if (rawJson != null) applyPatchJson(rawJson)
        }

        override fun snapshot(): RustClientPreferences = synchronized(lock) { current }
        override fun revision(): Long = synchronized(lock) { rev }

        override fun applyPatchJson(patchJson: String): RustClientPreferences = synchronized(lock) {
            val next = parseAndMerge(current, patchJson)
            if (next != current) { current = next; rev += 1L }
            current
        }

        override fun toJson(): String = synchronized(lock) {
            JSONObject()
                .put("theme", current.theme.wire)
                .put("agentVisibility", current.agentVisibility.wire)
                .put("notificationPrivacy", current.notificationPrivacy.wire)
                .put("compactDensity", current.compactDensity)
                .put("hapticsEnabled", current.hapticsEnabled)
                .put("activeMachineId", current.activeMachineId ?: JSONObject.NULL)
                .put("liveActivitiesEnabled", current.liveActivitiesEnabled)
                .put("syncHostTheme", current.syncHostTheme)
                .put("locale", current.locale)
                .toString()
        }

        override fun resetDefaults(): RustClientPreferences = synchronized(lock) {
            val defaults = RustClientPreferences()
            if (current != defaults) { current = defaults; rev += 1L }
            current
        }
    }

    private fun parseAndMerge(base: RustClientPreferences, rawJson: String): RustClientPreferences {
        if (rawJson.toByteArray(Charsets.UTF_8).size > MAX_JSON_BYTES) throw IllegalArgumentException("preferences JSON exceeds $MAX_JSON_BYTES bytes")
        val obj = parseStrictJsonObject(rawJson)
        var next = base
        val seen = HashSet<String>()
        val keys = obj.keys()
        while (keys.hasNext()) {
            val key = keys.next()
            val canonical = when (key) {
                "theme" -> "theme"
                "agentVisibility", "agent_visibility" -> "agentVisibility"
                "notificationPrivacy", "notification_privacy" -> "notificationPrivacy"
                "compactDensity", "compact_density" -> "compactDensity"
                "hapticsEnabled", "haptics_enabled" -> "hapticsEnabled"
                "activeMachineId", "active_machine_id" -> "activeMachineId"
                "liveActivitiesEnabled", "live_activities_enabled" -> "liveActivitiesEnabled"
                "syncHostTheme", "sync_host_theme" -> "syncHostTheme"
                "locale" -> "locale"
                else -> throw IllegalArgumentException("unknown preference key")
            }
            if (!seen.add(canonical)) throw IllegalArgumentException("conflicting alias for preference `$canonical`")
            val value = obj.get(key)
            next = when (canonical) {
                "theme" -> next.copy(theme = (value as? String)?.let(RustThemePreference::fromWire) ?: throw IllegalArgumentException("invalid theme"))
                "agentVisibility" -> next.copy(agentVisibility = (value as? String)?.let(RustAgentVisibilityScope::fromWire) ?: throw IllegalArgumentException("invalid agentVisibility"))
                "notificationPrivacy" -> next.copy(notificationPrivacy = (value as? String)?.let(RustNotificationPrivacyMode::fromWire) ?: throw IllegalArgumentException("invalid notificationPrivacy"))
                "compactDensity" -> next.copy(compactDensity = value as? Boolean ?: throw IllegalArgumentException("invalid compactDensity"))
                "hapticsEnabled" -> next.copy(hapticsEnabled = value as? Boolean ?: throw IllegalArgumentException("invalid hapticsEnabled"))
                "liveActivitiesEnabled" -> next.copy(liveActivitiesEnabled = value as? Boolean ?: throw IllegalArgumentException("invalid liveActivitiesEnabled"))
                "syncHostTheme" -> next.copy(syncHostTheme = value as? Boolean ?: throw IllegalArgumentException("invalid syncHostTheme"))
                "activeMachineId" -> when (value) {
                    JSONObject.NULL -> next.copy(activeMachineId = null)
                    is String -> {
                        val id = value.trim()
                        if (id.isEmpty() || id.toByteArray(Charsets.UTF_8).size > MAX_MACHINE_ID_BYTES || id.any { it.isISOControl() || it.isWhitespace() }) {
                            throw IllegalArgumentException("invalid activeMachineId")
                        }
                        next.copy(activeMachineId = id)
                    }
                    else -> throw IllegalArgumentException("invalid activeMachineId")
                }
                "locale" -> {
                    // Matches Rust `preferences/store.rs:406-424` (1..=32 ASCII bytes, alphanumeric / '-' / '_').
                    val trimmed = (value as? String)?.trim() ?: throw IllegalArgumentException("invalid locale")
                    val bytes = trimmed.toByteArray(Charsets.UTF_8).size
                    if (bytes == 0 || bytes > MAX_LOCALE_BYTES || !trimmed.all { it in 'a'..'z' || it in 'A'..'Z' || it in '0'..'9' || it == '-' || it == '_' }) {
                        throw IllegalArgumentException("invalid locale")
                    }
                    next.copy(locale = trimmed)
                }
                else -> next
            }
        }
        return next
    }
}
