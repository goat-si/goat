package si.goat.mobile.features.settings

import org.json.JSONObject

/** Volatile local preferences when the native store cannot be loaded. */
internal class UnavailablePreferencesStore(rawJson: String?) : RustPreferencesStoreBinding {
    private var current = RustClientPreferences()
    private var rev = 0L

    init { if (rawJson != null) applyPatchJson(rawJson) }

    override fun snapshot(): RustClientPreferences = synchronized(this) { current }
    override fun revision(): Long = synchronized(this) { rev }

    override fun applyPatchJson(patchJson: String): RustClientPreferences = synchronized(this) {
        val obj = parseStrictJsonObject(patchJson)
        val old = current
        current = old.copy(
            theme = obj.optString("theme").let { RustThemePreference.fromWire(it) } ?: old.theme,
            agentVisibility = obj.optString("agentVisibility").let { RustAgentVisibilityScope.fromWire(it) } ?: old.agentVisibility,
            notificationPrivacy = obj.optString("notificationPrivacy").let { RustNotificationPrivacyMode.fromWire(it) } ?: old.notificationPrivacy,
            compactDensity = obj.opt("compactDensity") as? Boolean ?: old.compactDensity,
            hapticsEnabled = obj.opt("hapticsEnabled") as? Boolean ?: old.hapticsEnabled,
            activeMachineId = if (obj.has("activeMachineId")) obj.opt("activeMachineId") as? String else old.activeMachineId,
            liveActivitiesEnabled = obj.opt("liveActivitiesEnabled") as? Boolean ?: old.liveActivitiesEnabled,
            syncHostTheme = obj.opt("syncHostTheme") as? Boolean ?: old.syncHostTheme,
            locale = obj.opt("locale") as? String ?: old.locale,
        )
        if (current != old) rev++
        current
    }

    override fun toJson(): String = synchronized(this) {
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

    override fun resetDefaults(): RustClientPreferences = synchronized(this) {
        if (current != RustClientPreferences()) { current = RustClientPreferences(); rev++ }
        current
    }
}
