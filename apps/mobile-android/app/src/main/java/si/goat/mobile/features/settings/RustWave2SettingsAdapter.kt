package si.goat.mobile.features.settings

import org.json.JSONArray
import org.json.JSONObject
import org.json.JSONTokener
import si.goat.mobile.core.ffi.MobileCoreStandInSeam
import si.goat.mobile.core.ffi.Wave2DirectCorePlatformUniFfi

/**
 * Zero-reflection, R8-safe domain-local adapters over:
 * 1. Rust `PreferencesStoreHandle` (`crates/goat2-client-ffi/src/core_platform_ffi/handles.rs`).
 * 2. Rust Wave-2 `SettingsSuiteStoreHandle` (`crates/goat2-client-ffi/src/domains_parity_ffi/settings_suite.rs`).
 * 3. Rust Wave-2 `wire_redact_diagnostics_text` / `wire_redact_diagnostics_json`
 *    (`crates/goat2-client-ffi/src/wire_rich_ffi.rs`).
 *
 * Uses direct compile-time UniFFI calls via `Wave2DirectCorePlatformUniFfi` with JVM-only
 * `LinkageError` fallback when running unit tests without Android `.so`.
 */

enum class RustThemePreference(val wire: String) {
    SYSTEM("system"), LIGHT("light"), DARK("dark");
    companion object { fun fromWire(raw: String): RustThemePreference? = entries.firstOrNull { it.wire == raw } }
}

enum class RustAgentVisibilityScope(val wire: String) {
    OWNED_AGENTS_ONLY("owned_agents_only"), ALL_WORKSPACE_AGENTS("all_workspace_agents");
    companion object { fun fromWire(raw: String): RustAgentVisibilityScope? = entries.firstOrNull { it.wire == raw } }
}

enum class RustNotificationPrivacyMode(val wire: String) {
    SAFE_GENERIC("safe_generic"), FULL_PREVIEW("full_preview");
    companion object { fun fromWire(raw: String): RustNotificationPrivacyMode? = entries.firstOrNull { it.wire == raw } }
}

/** 1:1 mirror of `FfiClientPreferences` (`crates/goat2-client-ffi/src/core_platform_ffi/types.rs`). */
data class RustClientPreferences(
    val theme: RustThemePreference = RustThemePreference.SYSTEM,
    val agentVisibility: RustAgentVisibilityScope = RustAgentVisibilityScope.OWNED_AGENTS_ONLY,
    val notificationPrivacy: RustNotificationPrivacyMode = RustNotificationPrivacyMode.FULL_PREVIEW,
    val compactDensity: Boolean = false,
    val hapticsEnabled: Boolean = true,
    val activeMachineId: String? = null,
    val liveActivitiesEnabled: Boolean = true,
    val syncHostTheme: Boolean = true,
    val locale: String = "system",
)

/** 1:1 mirror of `PreferencesStoreHandle` UniFFI object methods. */
interface RustPreferencesStoreBinding {
    fun snapshot(): RustClientPreferences
    fun revision(): Long
    fun applyPatchJson(patchJson: String): RustClientPreferences
    fun toJson(): String
    fun resetDefaults(): RustClientPreferences
}

object RustPreferencesStoreAdapter {

    @Volatile private var factoryOverride: ((String?) -> RustPreferencesStoreBinding)? = null
    internal fun setFactoryOverrideForTests(factory: ((String?) -> RustPreferencesStoreBinding)?) { factoryOverride = factory }
    internal fun resetForTests() { factoryOverride = null }

    fun open(rawJson: String? = null): RustPreferencesStoreBinding {
        factoryOverride?.let { return it(rawJson) }
        return Wave2DirectCorePlatformUniFfi.openPreferencesStore(rawJson)
            ?: MobileCoreStandInSeam.openPreferencesStore(rawJson)
    }


}

/** 1:1 mirror of `FfiSettingsSection` (`domains_parity_ffi/settings_suite.rs`). */
enum class RustSettingsSection(val wire: String, val snapshotKey: String) {
    PROVIDER_ACCOUNTS("provider_accounts", "providerAccounts"),
    SKILLS("skills", "skills"),
    MCP_SERVERS("mcp_servers", "mcpServers"),
    SCHEDULED_TASKS("scheduled_tasks", "scheduledTasks"),
    WEBHOOKS("webhooks", "webhooks"),
    APP_EVENTS("app_events", "appEvents"),
    COMPUTER_USE("computer_use", "computerUse"),
    NOTIFICATIONS("notifications", "notifications"),
    BOT_NOTES("bot_notes", "botNotes"),
    FLEET_UPDATE("fleet_update", "fleetUpdate"),
    APPEARANCE("appearance", "appearance"),
    PROACTIVE("proactive", "proactive"),
}

data class RustSettingsMachineRef(val nodeId: String, val name: String)
data class RustSettingsSnapshotEnvelope(val schemaVersion: Int, val environmentId: String, val revision: Long, val payloadJson: String)
data class RustSettingsFrameEnvelope(
    val schemaVersion: Int,
    val frameType: String,
    val reqId: String,
    val clientRequestId: String,
    val frameJson: String,
) {
    override fun toString(): String =
        "RustSettingsFrameEnvelope(schemaVersion=$schemaVersion, frameType=$frameType, reqId=$reqId, " +
            "clientRequestId=$clientRequestId, frameJson=[REDACTED ${frameJson.toByteArray(Charsets.UTF_8).size} bytes])"
}

/** 1:1 mirror of `SettingsSuiteStoreHandle` UniFFI object methods (`origin/goat2_rust_wave2_base`). */
interface RustSettingsSuiteStoreBinding {
    fun schemaVersion(): Int
    fun listEnvironments(): List<String>
    fun revision(environmentId: String): Long
    fun removeEnvironment(environmentId: String): Boolean
    fun hydrateSectionJson(environmentId: String, section: RustSettingsSection, payloadJson: String): RustSettingsSnapshotEnvelope
    fun mergeNotificationPreferencesJson(environmentId: String, patchJson: String): RustSettingsSnapshotEnvelope
    fun snapshotEnvironmentJson(environmentId: String): RustSettingsSnapshotEnvelope
    fun snapshotSectionJson(environmentId: String, section: RustSettingsSection): RustSettingsSnapshotEnvelope
    fun buildRotateWebhookToken(reqId: String, clientRequestId: String, scheduledTaskId: String): RustSettingsFrameEnvelope
    fun buildListWebhookDeliveries(reqId: String, clientRequestId: String, scheduledTaskId: String, deliveryId: String? = null): RustSettingsFrameEnvelope
    fun buildReplayWebhookDelivery(reqId: String, clientRequestId: String, scheduledTaskId: String, deliveryId: String): RustSettingsFrameEnvelope
    fun buildTestWebhookTask(reqId: String, clientRequestId: String, scheduledTaskId: String, body: String? = null): RustSettingsFrameEnvelope
    fun buildListAppEventCatalog(reqId: String, clientRequestId: String): RustSettingsFrameEnvelope
    fun buildListAppEventAttempts(reqId: String, clientRequestId: String, scheduledTaskId: String): RustSettingsFrameEnvelope
    fun buildTestAppEventTask(reqId: String, clientRequestId: String, scheduledTaskId: String, text: String? = null): RustSettingsFrameEnvelope
    fun buildListComputerUseApps(reqId: String, clientRequestId: String, threadId: String, machine: RustSettingsMachineRef? = null): RustSettingsFrameEnvelope
    fun buildResumeComputerUse(reqId: String, clientRequestId: String, machine: RustSettingsMachineRef? = null): RustSettingsFrameEnvelope
    fun buildStopComputerUse(reqId: String, clientRequestId: String, reason: String? = null, machine: RustSettingsMachineRef? = null): RustSettingsFrameEnvelope
    fun buildRevokeComputerUseApp(reqId: String, clientRequestId: String, threadId: String, app: String, machine: RustSettingsMachineRef? = null): RustSettingsFrameEnvelope
    fun buildComputerUsePermissions(reqId: String, clientRequestId: String, machine: RustSettingsMachineRef? = null): RustSettingsFrameEnvelope
    fun buildRescanGlobalSkills(reqId: String, clientRequestId: String, threadId: String? = null, machine: RustSettingsMachineRef? = null, cwd: String? = null, includeBuiltIn: Boolean? = null): RustSettingsFrameEnvelope
    fun buildListBotNotes(reqId: String, clientRequestId: String, botId: String): RustSettingsFrameEnvelope
    fun buildWriteBotNotes(reqId: String, clientRequestId: String, botId: String, text: String, expectedRevision: String? = null): RustSettingsFrameEnvelope
    fun buildFleetUpdateCheck(reqId: String, clientRequestId: String, includeRuntimes: Boolean? = null, force: Boolean? = null, hosts: List<String>? = null): RustSettingsFrameEnvelope
    fun buildReadAppearance(reqId: String, clientRequestId: String): RustSettingsFrameEnvelope
    fun buildProactiveActionJson(reqId: String, clientRequestId: String, actionJson: String): RustSettingsFrameEnvelope
}

object RustWave2SettingsAdapter {
    const val SCHEMA_VERSION = 1
    const val REDACTION_MARKER = "[REDACTED]"
    private const val MAX_EXTRA_KEYS = 64
    private val HH_MM_REGEX = Regex("""^(?:[01]\d|2[0-3]):[0-5]\d$""")
    private val KNOWN_NOTIF_KEYS = setOf("agentScope", "quietHours", "turnCompleteMode", "phoneDelivery", "phoneOnlyWhenAway", "awayAfterSecs", "heldEscalationSecs", "muteExemptNeedsYou", "goatBotAlerts", "hidePreviews")
    private val KNOWN_QH_KEYS = setOf("enabled", "start", "end", "timezone")

    @Volatile private var storeFactoryOverride: (() -> RustSettingsSuiteStoreBinding)? = null
    @Volatile private var redactorOverride: RustDiagnosticsRedactorBinding? = null

    internal fun setOverridesForTests(storeFactory: (() -> RustSettingsSuiteStoreBinding)? = null, redactor: RustDiagnosticsRedactorBinding? = null) {
        storeFactoryOverride = storeFactory
        redactorOverride = redactor
    }

    internal fun resetForTests() {
        storeFactoryOverride = null
        redactorOverride = null
    }

    fun openSettingsStore(): RustSettingsSuiteStoreBinding {
        storeFactoryOverride?.let { return it() }
        return Wave2DirectCorePlatformUniFfi.openSettingsSuiteStore()
            ?: MobileCoreStandInSeam.openSettingsStore()
    }

    fun redactDiagnosticsText(text: String): String {
        redactorOverride?.let { return it.redactDiagnosticsText(text) }
        return Wave2DirectCorePlatformUniFfi.wireRedactDiagnosticsText(text)
            ?: MobileCoreStandInSeam.redactDiagnosticsText(text)
    }

    fun redactDiagnosticsJson(rawJson: String): String {
        redactorOverride?.let { return it.redactDiagnosticsJson(rawJson) }
        return Wave2DirectCorePlatformUniFfi.wireRedactDiagnosticsJson(rawJson)
            ?: MobileCoreStandInSeam.redactDiagnosticsJson(rawJson)
    }

    /** Pure detached merge helper used before RPC dispatch so store state is never mutated on RPC failure. */
    internal fun previewMergedNotificationsJson(current: JSONObject, patch: JSONObject): JSONObject =
        mergeNotificationsRoot(JSONObject(current.toString()), patch)

    internal fun isPlainLine(s: String): Boolean = !s.any { it.isISOControl() || it == '\u2028' || it == '\u2029' }

    internal fun mergeNotificationsRoot(base: JSONObject, root: JSONObject): JSONObject {
        val next = JSONObject(base.toString())
        val patchObj: JSONObject? = when {
            root.has("settings") -> {
                val settingsObj = root.get("settings") as? JSONObject ?: throw IllegalArgumentException("settings must be a JSON object")
                var applied = false
                if (settingsObj.has("goatBotAlerts")) { applyGoatBotAlerts(next, settingsObj.get("goatBotAlerts")); applied = true }
                if (settingsObj.has("notifications")) {
                    settingsObj.get("notifications") as? JSONObject ?: throw IllegalArgumentException("settings.notifications must be a JSON object")
                } else if (applied) null else throw IllegalArgumentException("expected settings.notifications or settings.goatBotAlerts")
            }
            root.has("notifications") -> {
                if (root.has("goatBotAlerts")) applyGoatBotAlerts(next, root.get("goatBotAlerts"))
                root.get("notifications") as? JSONObject ?: throw IllegalArgumentException("notifications must be a JSON object")
            }
            else -> root
        }
        if (patchObj == null) return next
        val keys = patchObj.keys()
        while (keys.hasNext()) {
            val key = keys.next()
            val value = patchObj.get(key)
            when (key) {
                "agentScope" -> when {
                    value == JSONObject.NULL -> next.remove("agentScope")
                    value is String && (value == "all_agents" || value == "owned_agents_only") -> next.put("agentScope", value)
                    else -> throw IllegalArgumentException("invalid agentScope")
                }
                "turnCompleteMode" -> {
                    if (value !is String || value !in setOf("off", "unfocused", "long_only", "always")) throw IllegalArgumentException("invalid turnCompleteMode")
                    next.put("turnCompleteMode", value)
                }
                "phoneDelivery" -> {
                    if (value != "always" && value != "when_away") throw IllegalArgumentException("invalid phoneDelivery")
                    next.put("phoneDelivery", value)
                }
                "phoneOnlyWhenAway", "muteExemptNeedsYou", "hidePreviews" -> next.put(key, value as? Boolean ?: throw IllegalArgumentException("invalid boolean `$key`"))
                "awayAfterSecs" -> next.put("awayAfterSecs", requireIntegralLong(value, "awayAfterSecs", 5L..3600L).toInt())
                "heldEscalationSecs" -> next.put("heldEscalationSecs", requireIntegralLong(value, "heldEscalationSecs", 0L..300L).toInt())
                "goatBotAlerts" -> applyGoatBotAlerts(next, value)
                "quietHours" -> mergeQuietHours(next, value)
                else -> {
                    if (value == JSONObject.NULL) next.remove(key)
                    else {
                        if (!next.has(key) && countExtraKeys(next, KNOWN_NOTIF_KEYS) >= MAX_EXTRA_KEYS) {
                            throw IllegalArgumentException("capacity exceeded for notifications.extra (limit: $MAX_EXTRA_KEYS)")
                        }
                        next.put(key, value)
                    }
                }
            }
        }
        // The two members always say the same. A change that names only the older one moves the newer one too, for a
        // computer that has it (settings_suite/notifications.rs).
        if (next.has("phoneDelivery")) {
            if (patchObj.has("phoneDelivery") || !patchObj.has("phoneOnlyWhenAway")) {
                next.put("phoneOnlyWhenAway", next.getString("phoneDelivery") == "when_away")
            } else {
                next.put("phoneDelivery", if (next.getBoolean("phoneOnlyWhenAway")) "when_away" else "always")
            }
        }
        return next
    }

    private fun applyGoatBotAlerts(target: JSONObject, value: Any?) {
        when {
            value == JSONObject.NULL -> target.remove("goatBotAlerts")
            value is String && value.trim().isNotEmpty() && isPlainLine(value) -> target.put("goatBotAlerts", value.trim())
            else -> throw IllegalArgumentException("invalid goatBotAlerts")
        }
    }

    private fun mergeQuietHours(target: JSONObject, value: Any?) {
        if (value == JSONObject.NULL) { target.remove("quietHours"); return }
        val qhPatch = value as? JSONObject ?: throw IllegalArgumentException("invalid quietHours")
        val qh = target.optJSONObject("quietHours")?.let { JSONObject(it.toString()) }
            ?: JSONObject().put("enabled", false).put("start", "22:00").put("end", "08:00")
        val qKeys = qhPatch.keys()
        while (qKeys.hasNext()) {
            val qk = qKeys.next()
            val qv = qhPatch.get(qk)
            when (qk) {
                "enabled" -> qh.put("enabled", qv as? Boolean ?: throw IllegalArgumentException("invalid quietHours.enabled"))
                "start", "end" -> {
                    val s = (qv as? String)?.trim() ?: throw IllegalArgumentException("invalid quietHours.$qk")
                    if (!HH_MM_REGEX.matches(s)) throw IllegalArgumentException("quietHours.$qk must be strict 24-hour HH:MM")
                    qh.put(qk, s)
                }
                "timezone" -> when {
                    qv == JSONObject.NULL -> qh.remove("timezone")
                    qv is String -> qv.trim().let { if (it.isEmpty()) qh.remove("timezone") else qh.put("timezone", it) }
                    else -> throw IllegalArgumentException("invalid quietHours.timezone")
                }
                else -> {
                    if (qv == JSONObject.NULL) qh.remove(qk)
                    else {
                        if (!qh.has(qk) && countExtraKeys(qh, KNOWN_QH_KEYS) >= MAX_EXTRA_KEYS) {
                            throw IllegalArgumentException("capacity exceeded for quietHours.extra (limit: $MAX_EXTRA_KEYS)")
                        }
                        qh.put(qk, qv)
                    }
                }
            }
        }
        target.put("quietHours", qh)
    }

    private fun countExtraKeys(obj: JSONObject, known: Set<String>): Int {
        var count = 0
        val keys = obj.keys()
        while (keys.hasNext()) if (keys.next() !in known) count++
        return count
    }

    internal fun requireIntegralLong(value: Any?, field: String, range: LongRange): Long {
        val v = when (value) {
            is Int -> value.toLong()
            is Long -> value
            else -> throw IllegalArgumentException("`$field` must be an integer")
        }
        if (v !in range) throw IllegalArgumentException("`$field` must be in ${range.first}..${range.last}")
        return v
    }
}

/** Strict JSON object parser rejecting duplicate keys at any nesting depth and trailing non-whitespace tokens. */
internal fun parseStrictJsonObject(raw: String): JSONObject {
    val tokener = JSONTokener(raw)
    val first = tokener.nextClean()
    if (first != '{') throw IllegalArgumentException("expected JSON object")
    val obj = readStrictObject(tokener, 0)
    if (tokener.nextClean() != '\u0000') throw IllegalArgumentException("trailing garbage after JSON object")
    return obj
}

private fun readStrictObject(t: JSONTokener, depth: Int): JSONObject {
    if (depth > 32) throw IllegalArgumentException("JSON nesting too deep")
    val obj = JSONObject()
    val seen = HashSet<String>()
    var c = t.nextClean()
    if (c == '}') return obj
    t.back()
    while (true) {
        val keyToken = t.nextClean()
        if (keyToken != '"') throw IllegalArgumentException("expected quoted JSON object key")
        val key = t.nextString('"')
        if (!seen.add(key)) throw IllegalArgumentException("duplicate JSON key")
        if (t.nextClean() != ':') throw IllegalArgumentException("expected ':' after key")
        obj.put(key, readStrictValue(t, depth + 1))
        when (t.nextClean()) {
            ',' -> continue
            '}' -> return obj
            else -> throw IllegalArgumentException("expected ',' or '}'")
        }
    }
}

private fun readStrictArray(t: JSONTokener, depth: Int): JSONArray {
    if (depth > 32) throw IllegalArgumentException("JSON nesting too deep")
    val arr = JSONArray()
    var c = t.nextClean()
    if (c == ']') return arr
    t.back()
    while (true) {
        arr.put(readStrictValue(t, depth + 1))
        when (t.nextClean()) {
            ',' -> continue
            ']' -> return arr
            else -> throw IllegalArgumentException("expected ',' or ']'")
        }
    }
}

private fun readStrictValue(t: JSONTokener, depth: Int): Any = when (val c = t.nextClean()) {
    '{' -> readStrictObject(t, depth)
    '[' -> readStrictArray(t, depth)
    '"' -> t.nextString('"')
    '\u0000' -> throw IllegalArgumentException("unexpected end of JSON")
    else -> {
        t.back()
        val v = runCatching { t.nextValue() }.getOrElse { throw IllegalArgumentException("invalid JSON value", it) }
        if (v is String) throw IllegalArgumentException("unquoted string token in JSON")
        v
    }
}

/** 1:1 mirror of `wire_redact_diagnostics_text` and `wire_redact_diagnostics_json`. */
interface RustDiagnosticsRedactorBinding {
    fun redactDiagnosticsText(text: String): String
    fun redactDiagnosticsJson(rawJson: String): String
}

internal object UnavailableDiagnosticsRedactor : RustDiagnosticsRedactorBinding {
    override fun redactDiagnosticsText(text: String): String = RustWave2SettingsAdapter.REDACTION_MARKER
    override fun redactDiagnosticsJson(rawJson: String): String = RustWave2SettingsAdapter.REDACTION_MARKER
}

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

/** Read-only defaults when native settings are unavailable; commands cannot be created. */
internal class UnavailableSettingsStore : RustSettingsSuiteStoreBinding {
    private fun unavailable(): Nothing = throw IllegalStateException("Native settings store is unavailable")
    override fun schemaVersion() = RustWave2SettingsAdapter.SCHEMA_VERSION
    override fun listEnvironments() = emptyList<String>()
    override fun revision(environmentId: String) = 0L
    override fun removeEnvironment(environmentId: String): Boolean = unavailable()
    override fun hydrateSectionJson(environmentId: String, section: RustSettingsSection, payloadJson: String): RustSettingsSnapshotEnvelope = unavailable()
    override fun mergeNotificationPreferencesJson(environmentId: String, patchJson: String): RustSettingsSnapshotEnvelope = unavailable()
    override fun snapshotEnvironmentJson(environmentId: String): RustSettingsSnapshotEnvelope =
        envelope(environmentId, JSONObject().put("notifications", defaultNotifications()))
    override fun snapshotSectionJson(environmentId: String, section: RustSettingsSection): RustSettingsSnapshotEnvelope =
        envelope(environmentId, JSONObject().put("section", section.wire).put("data", if (section == RustSettingsSection.NOTIFICATIONS) defaultNotifications() else JSONObject()))
    private fun envelope(id: String, obj: JSONObject): RustSettingsSnapshotEnvelope {
        obj.put("schemaVersion", schemaVersion()).put("environmentId", id).put("revision", 0)
        return RustSettingsSnapshotEnvelope(schemaVersion(), id, 0L, obj.toString())
    }
    private fun defaultNotifications() = JSONObject().put("turnCompleteMode", "unfocused")
        .put("phoneOnlyWhenAway", false).put("awayAfterSecs", 60).put("heldEscalationSecs", 30).put("muteExemptNeedsYou", true)
    override fun buildRotateWebhookToken(reqId: String, clientRequestId: String, scheduledTaskId: String): RustSettingsFrameEnvelope = unavailable()
    override fun buildListWebhookDeliveries(reqId: String, clientRequestId: String, scheduledTaskId: String, deliveryId: String?): RustSettingsFrameEnvelope = unavailable()
    override fun buildReplayWebhookDelivery(reqId: String, clientRequestId: String, scheduledTaskId: String, deliveryId: String): RustSettingsFrameEnvelope = unavailable()
    override fun buildTestWebhookTask(reqId: String, clientRequestId: String, scheduledTaskId: String, body: String?): RustSettingsFrameEnvelope = unavailable()
    override fun buildListAppEventCatalog(reqId: String, clientRequestId: String): RustSettingsFrameEnvelope = unavailable()
    override fun buildListAppEventAttempts(reqId: String, clientRequestId: String, scheduledTaskId: String): RustSettingsFrameEnvelope = unavailable()
    override fun buildTestAppEventTask(reqId: String, clientRequestId: String, scheduledTaskId: String, text: String?): RustSettingsFrameEnvelope = unavailable()
    override fun buildListComputerUseApps(reqId: String, clientRequestId: String, threadId: String, machine: RustSettingsMachineRef?): RustSettingsFrameEnvelope = unavailable()
    override fun buildResumeComputerUse(reqId: String, clientRequestId: String, machine: RustSettingsMachineRef?): RustSettingsFrameEnvelope = unavailable()
    override fun buildStopComputerUse(reqId: String, clientRequestId: String, reason: String?, machine: RustSettingsMachineRef?): RustSettingsFrameEnvelope = unavailable()
    override fun buildRevokeComputerUseApp(reqId: String, clientRequestId: String, threadId: String, app: String, machine: RustSettingsMachineRef?): RustSettingsFrameEnvelope = unavailable()
    override fun buildComputerUsePermissions(reqId: String, clientRequestId: String, machine: RustSettingsMachineRef?): RustSettingsFrameEnvelope = unavailable()
    override fun buildRescanGlobalSkills(reqId: String, clientRequestId: String, threadId: String?, machine: RustSettingsMachineRef?, cwd: String?, includeBuiltIn: Boolean?): RustSettingsFrameEnvelope = unavailable()
    override fun buildListBotNotes(reqId: String, clientRequestId: String, botId: String): RustSettingsFrameEnvelope = unavailable()
    override fun buildWriteBotNotes(reqId: String, clientRequestId: String, botId: String, text: String, expectedRevision: String?): RustSettingsFrameEnvelope = unavailable()
    override fun buildFleetUpdateCheck(reqId: String, clientRequestId: String, includeRuntimes: Boolean?, force: Boolean?, hosts: List<String>?): RustSettingsFrameEnvelope = unavailable()
    override fun buildReadAppearance(reqId: String, clientRequestId: String): RustSettingsFrameEnvelope = unavailable()
    override fun buildProactiveActionJson(reqId: String, clientRequestId: String, actionJson: String): RustSettingsFrameEnvelope = unavailable()
}
