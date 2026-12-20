package si.goat.mobile.features.settings

import org.json.JSONArray
import org.json.JSONObject
import java.util.Locale

/**
 * Zero-reflection, R8-safe domain-local adapters over:
 * 1. Rust `PreferencesStoreHandle` (`crates/goat2-client-ffi/src/core_platform_ffi/handles.rs`).
 * 2. Rust Wave-2 `SettingsSuiteStoreHandle` (`crates/goat2-client-ffi/src/domains_parity_ffi/settings_suite.rs`).
 * 3. Rust Wave-2 `wire_redact_diagnostics_text` / `wire_redact_diagnostics_json`
 *    (`crates/goat2-client-ffi/src/wire_rich_ffi.rs`).
 *
 * Standalone `:app` builds on `origin/goat2_android_beta6_ready` compile without generated
 * `expo.modules.goatpenrs.core.*` UniFFI bindings (`hasStandaloneUniFfiBindings = false`).
 * Zero `java.lang.reflect` / `Class.forName` keeps R8 happy today and flips directly to
 * compile-time UniFFI calls in 5 lines at each `BETA7_DIRECT_UNIFFI_BIND` marker.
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
    val notificationPrivacy: RustNotificationPrivacyMode = RustNotificationPrivacyMode.SAFE_GENERIC,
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
    private const val MAX_JSON_BYTES = 64 * 1024
    private const val MAX_MACHINE_ID_BYTES = 128
    private const val MAX_LOCALE_BYTES = 32
    private val LOCALE_TAG_REGEX = Regex("""^[A-Za-z]{2,3}(?:-[A-Za-z0-9]{2,8}){0,3}$""")

    @Volatile private var factoryOverride: ((String?) -> RustPreferencesStoreBinding)? = null
    internal fun setFactoryOverrideForTests(factory: ((String?) -> RustPreferencesStoreBinding)?) { factoryOverride = factory }
    internal fun resetForTests() { factoryOverride = null }

    fun open(rawJson: String? = null): RustPreferencesStoreBinding {
        factoryOverride?.let { return it(rawJson) }
        // BETA7_DIRECT_UNIFFI_BIND:
        //   val handle = if (rawJson == null) PreferencesStoreHandle() else PreferencesStoreHandle.fromJson(rawJson)
        //   return DirectPreferencesStoreBinding(handle)
        return FallbackPreferencesStoreBinding(rawJson)
    }

    private class FallbackPreferencesStoreBinding(rawJson: String?) : RustPreferencesStoreBinding {
        private val lock = Any()
        private var current = if (rawJson != null) parseAndMerge(RustClientPreferences(), rawJson) else RustClientPreferences()
        private var rev = 0L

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
        val trimmed = rawJson.trim()
        if (!trimmed.startsWith("{") || !trimmed.endsWith("}")) throw IllegalArgumentException("preferences patch must be a JSON object")
        val obj = runCatching { JSONObject(trimmed) }.getOrElse { throw IllegalArgumentException("invalid preferences JSON", it) }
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
                    val tag = (value as? String)?.trim() ?: throw IllegalArgumentException("invalid locale")
                    val normalized = if (tag.equals("system", ignoreCase = true)) "system"
                    else if (tag.toByteArray(Charsets.UTF_8).size <= MAX_LOCALE_BYTES && LOCALE_TAG_REGEX.matches(tag)) tag
                    else throw IllegalArgumentException("invalid locale")
                    next.copy(locale = normalized)
                }
                else -> next
            }
        }
        return next
    }
}

/** 1:1 mirror of `FfiSettingsSection` (`domains_parity_ffi/settings_suite.rs`). */
enum class RustSettingsSection(val wire: String) {
    PROVIDER_ACCOUNTS("provider_accounts"), SKILLS("skills"), MCP_SERVERS("mcp_servers"),
    SCHEDULED_TASKS("scheduled_tasks"), WEBHOOKS("webhooks"), APP_EVENTS("app_events"),
    COMPUTER_USE("computer_use"), NOTIFICATIONS("notifications"), BOT_NOTES("bot_notes"),
    FLEET_UPDATE("fleet_update"), APPEARANCE("appearance"), PROACTIVE("proactive"),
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

/** 1:1 mirror of `wire_redact_diagnostics_text` and `wire_redact_diagnostics_json`. */
interface RustDiagnosticsRedactorBinding {
    fun redactDiagnosticsText(text: String): String
    fun redactDiagnosticsJson(rawJson: String): String
}

object RustWave2SettingsAdapter {
    const val SCHEMA_VERSION = 1
    const val REDACTION_MARKER = "[REDACTED]"
    private const val MAX_ENVIRONMENTS = 64
    private const val MAX_PAYLOAD_JSON_BYTES = 2 * 1024 * 1024
    private const val MAX_DIAGNOSTICS_BYTES = 256 * 1024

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
        // BETA7_DIRECT_UNIFFI_BIND: return DirectSettingsSuiteStoreBinding(SettingsSuiteStoreHandle())
        return FallbackSettingsSuiteStoreBinding()
    }

    fun redactDiagnosticsText(text: String): String {
        redactorOverride?.let { return it.redactDiagnosticsText(text) }
        // BETA7_DIRECT_UNIFFI_BIND: return wireRedactDiagnosticsText(text)
        return FallbackDiagnosticsRedactor.redactDiagnosticsText(text)
    }

    fun redactDiagnosticsJson(rawJson: String): String {
        redactorOverride?.let { return it.redactDiagnosticsJson(rawJson) }
        // BETA7_DIRECT_UNIFFI_BIND: return wireRedactDiagnosticsJson(rawJson)
        return FallbackDiagnosticsRedactor.redactDiagnosticsJson(rawJson)
    }

    private data class EnvBucket(var revision: Long = 0L, val sections: LinkedHashMap<RustSettingsSection, JSONObject> = LinkedHashMap())

    private class FallbackSettingsSuiteStoreBinding : RustSettingsSuiteStoreBinding {
        private val lock = Any()
        private val envs = LinkedHashMap<String, EnvBucket>()

        override fun schemaVersion(): Int = SCHEMA_VERSION
        override fun listEnvironments(): List<String> = synchronized(lock) { envs.keys.sorted() }
        override fun revision(environmentId: String): Long = synchronized(lock) { envs[requireId("environmentId", environmentId)]?.revision ?: 0L }
        override fun removeEnvironment(environmentId: String): Boolean = synchronized(lock) { envs.remove(requireId("environmentId", environmentId)) != null }

        override fun hydrateSectionJson(environmentId: String, section: RustSettingsSection, payloadJson: String): RustSettingsSnapshotEnvelope = synchronized(lock) {
            val id = requireId("environmentId", environmentId)
            val obj = parseObjectPayload(payloadJson)
            if (section == RustSettingsSection.NOTIFICATIONS) return@synchronized mergeNotificationPreferencesJson(id, payloadJson)
            val bucket = getOrCreateEnv(id)
            val normalized = when (section) {
                RustSettingsSection.SKILLS -> obj.optJSONObject("globalSkills") ?: obj
                RustSettingsSection.FLEET_UPDATE -> obj.optJSONObject("fleetUpdateCheck") ?: obj
                else -> obj
            }
            bucket.sections[section] = JSONObject(normalized.toString())
            bucket.revision += 1L
            sectionEnvelope(id, section, bucket)
        }

        override fun mergeNotificationPreferencesJson(environmentId: String, patchJson: String): RustSettingsSnapshotEnvelope = synchronized(lock) {
            val id = requireId("environmentId", environmentId)
            val root = parseObjectPayload(patchJson)
            val bucket = getOrCreateEnv(id)
            val current = bucket.sections[RustSettingsSection.NOTIFICATIONS]?.let { JSONObject(it.toString()) } ?: defaultNotificationsJson()
            val patchObj = root.optJSONObject("settings")?.optJSONObject("notifications") ?: root.optJSONObject("notifications") ?: root
            bucket.sections[RustSettingsSection.NOTIFICATIONS] = mergeNotifications(current, patchObj)
            bucket.revision += 1L
            sectionEnvelope(id, RustSettingsSection.NOTIFICATIONS, bucket)
        }

        override fun snapshotEnvironmentJson(environmentId: String): RustSettingsSnapshotEnvelope = synchronized(lock) {
            val id = requireId("environmentId", environmentId)
            val bucket = envs[id]
            val rev = bucket?.revision ?: 0L
            val out = JSONObject().put("schemaVersion", SCHEMA_VERSION).put("environmentId", id).put("revision", rev)
                .put("notifications", bucket?.sections?.get(RustSettingsSection.NOTIFICATIONS) ?: defaultNotificationsJson())
            bucket?.sections?.forEach { (sec, value) -> if (sec != RustSettingsSection.NOTIFICATIONS) out.put(sec.wire, JSONObject(value.toString())) }
            RustSettingsSnapshotEnvelope(SCHEMA_VERSION, id, rev, out.toString())
        }

        override fun snapshotSectionJson(environmentId: String, section: RustSettingsSection): RustSettingsSnapshotEnvelope = synchronized(lock) {
            val id = requireId("environmentId", environmentId)
            sectionEnvelope(id, section, envs[id] ?: EnvBucket())
        }

        override fun buildRotateWebhookToken(reqId: String, clientRequestId: String, scheduledTaskId: String) =
            frame("rotate_webhook_token", reqId, clientRequestId) { put("scheduledTaskId", requireId("scheduledTaskId", scheduledTaskId)) }

        override fun buildListWebhookDeliveries(reqId: String, clientRequestId: String, scheduledTaskId: String, deliveryId: String?) =
            frame("list_webhook_deliveries", reqId, clientRequestId) {
                put("scheduledTaskId", requireId("scheduledTaskId", scheduledTaskId))
                deliveryId?.let { put("deliveryId", requireId("deliveryId", it)) }
            }

        override fun buildReplayWebhookDelivery(reqId: String, clientRequestId: String, scheduledTaskId: String, deliveryId: String) =
            frame("replay_webhook_delivery", reqId, clientRequestId) {
                put("scheduledTaskId", requireId("scheduledTaskId", scheduledTaskId))
                put("deliveryId", requireId("deliveryId", deliveryId))
            }

        override fun buildTestWebhookTask(reqId: String, clientRequestId: String, scheduledTaskId: String, body: String?) =
            frame("test_webhook_task", reqId, clientRequestId) {
                put("scheduledTaskId", requireId("scheduledTaskId", scheduledTaskId))
                body?.let { put("body", it) }
            }

        override fun buildListAppEventCatalog(reqId: String, clientRequestId: String) =
            frame("list_app_event_catalog", reqId, clientRequestId) {}

        override fun buildListAppEventAttempts(reqId: String, clientRequestId: String, scheduledTaskId: String) =
            frame("list_app_event_attempts", reqId, clientRequestId) { put("scheduledTaskId", requireId("scheduledTaskId", scheduledTaskId)) }

        override fun buildTestAppEventTask(reqId: String, clientRequestId: String, scheduledTaskId: String, text: String?) =
            frame("test_app_event_task", reqId, clientRequestId) {
                put("scheduledTaskId", requireId("scheduledTaskId", scheduledTaskId))
                text?.let { put("text", it) }
            }

        override fun buildListComputerUseApps(reqId: String, clientRequestId: String, threadId: String, machine: RustSettingsMachineRef?) =
            frame("list_computer_use_apps", reqId, clientRequestId) { put("threadId", requireId("threadId", threadId)); putMachine(machine) }

        override fun buildResumeComputerUse(reqId: String, clientRequestId: String, machine: RustSettingsMachineRef?) =
            frame("resume_computer_use", reqId, clientRequestId) { putMachine(machine) }

        override fun buildStopComputerUse(reqId: String, clientRequestId: String, reason: String?, machine: RustSettingsMachineRef?) =
            frame("stop_computer_use", reqId, clientRequestId) { reason?.trim()?.takeIf { it.isNotEmpty() }?.let { put("reason", it) }; putMachine(machine) }

        override fun buildRevokeComputerUseApp(reqId: String, clientRequestId: String, threadId: String, app: String, machine: RustSettingsMachineRef?) =
            frame("revoke_computer_use_app", reqId, clientRequestId) { put("threadId", requireId("threadId", threadId)); put("app", requireId("app", app)); putMachine(machine) }

        override fun buildComputerUsePermissions(reqId: String, clientRequestId: String, machine: RustSettingsMachineRef?) =
            frame("computer_use_permissions", reqId, clientRequestId) { putMachine(machine) }

        override fun buildRescanGlobalSkills(reqId: String, clientRequestId: String, threadId: String?, machine: RustSettingsMachineRef?, cwd: String?, includeBuiltIn: Boolean?) =
            frame("rescan_global_skills", reqId, clientRequestId) {
                threadId?.let { put("threadId", requireId("threadId", it)) }
                putMachine(machine)
                cwd?.trim()?.takeIf { it.isNotEmpty() }?.let { put("cwd", it) }
                includeBuiltIn?.let { put("includeBuiltIn", it) }
            }

        override fun buildListBotNotes(reqId: String, clientRequestId: String, botId: String) =
            frame("list_bot_notes", reqId, clientRequestId) { put("botId", requireId("botId", botId)) }

        override fun buildWriteBotNotes(reqId: String, clientRequestId: String, botId: String, text: String, expectedRevision: String?) =
            frame("write_bot_notes", reqId, clientRequestId) {
                put("botId", requireId("botId", botId)); put("text", text)
                expectedRevision?.let { put("expectedRevision", requireId("expectedRevision", it)) }
            }

        override fun buildFleetUpdateCheck(reqId: String, clientRequestId: String, includeRuntimes: Boolean?, force: Boolean?, hosts: List<String>?) =
            frame("fleet_update_check", reqId, clientRequestId) {
                includeRuntimes?.let { put("includeRuntimes", it) }
                force?.let { put("force", it) }
                hosts?.let { list -> put("hosts", JSONArray(list.map { requireId("hosts", it) })) }
            }

        override fun buildReadAppearance(reqId: String, clientRequestId: String) =
            frame("read_appearance", reqId, clientRequestId) {}

        override fun buildProactiveActionJson(reqId: String, clientRequestId: String, actionJson: String): RustSettingsFrameEnvelope {
            val actionObj = parseObjectPayload(actionJson)
            return frame("proactive_action", reqId, clientRequestId) {
                val keys = actionObj.keys(); while (keys.hasNext()) { val k = keys.next(); put(k, actionObj.get(k)) }
            }
        }

        private fun getOrCreateEnv(id: String): EnvBucket = envs[id] ?: run {
            if (envs.size >= MAX_ENVIRONMENTS) throw IllegalArgumentException("capacity exceeded for environments (limit: $MAX_ENVIRONMENTS)")
            EnvBucket().also { envs[id] = it }
        }

        private fun sectionEnvelope(id: String, section: RustSettingsSection, bucket: EnvBucket): RustSettingsSnapshotEnvelope {
            val data = bucket.sections[section] ?: if (section == RustSettingsSection.NOTIFICATIONS) defaultNotificationsJson() else JSONObject()
            val payload = JSONObject().put("schemaVersion", SCHEMA_VERSION).put("environmentId", id)
                .put("section", section.wire).put("revision", bucket.revision).put("data", JSONObject(data.toString())).toString()
            return RustSettingsSnapshotEnvelope(SCHEMA_VERSION, id, bucket.revision, payload)
        }
    }

    private fun frame(type: String, reqId: String, clientRequestId: String, fill: JSONObject.() -> Unit): RustSettingsFrameEnvelope {
        val validReq = requireId("reqId", reqId)
        val validCid = requireId("clientRequestId", clientRequestId)
        val obj = JSONObject().put("type", type).put("reqId", validReq).put("clientRequestId", validCid).apply(fill)
        return RustSettingsFrameEnvelope(SCHEMA_VERSION, type, validReq, validCid, obj.toString())
    }

    private fun JSONObject.putMachine(machine: RustSettingsMachineRef?) {
        if (machine != null) put("machine", JSONObject().put("nodeId", requireId("machine.nodeId", machine.nodeId)).put("name", requireId("machine.name", machine.name)))
    }

    private fun requireId(field: String, raw: String): String {
        val trimmed = raw.trim()
        if (trimmed.isEmpty() || trimmed.any { it.isISOControl() }) throw IllegalArgumentException("invalid field `$field`")
        return trimmed
    }

    private fun parseObjectPayload(raw: String): JSONObject {
        if (raw.toByteArray(Charsets.UTF_8).size > MAX_PAYLOAD_JSON_BYTES) throw IllegalArgumentException("payload exceeds $MAX_PAYLOAD_JSON_BYTES bytes")
        return runCatching { JSONObject(raw) }.getOrElse { throw IllegalArgumentException("invalid JSON object payload", it) }
    }

    private fun defaultNotificationsJson(): JSONObject = JSONObject()
        .put("agentScope", "all_agents")
        .put("quietHours", JSONObject().put("enabled", false).put("start", "22:00").put("end", "08:00"))
        .put("turnCompleteMode", "unfocused")
        .put("phoneOnlyWhenAway", true)
        .put("awayAfterSecs", 60)
        .put("heldEscalationSecs", 30)
        .put("muteExemptNeedsYou", true)

    private fun mergeNotifications(base: JSONObject, patch: JSONObject): JSONObject {
        val next = JSONObject(base.toString())
        val keys = patch.keys()
        while (keys.hasNext()) {
            val key = keys.next()
            val value = patch.get(key)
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
                "phoneOnlyWhenAway", "muteExemptNeedsYou" -> next.put(key, value as? Boolean ?: throw IllegalArgumentException("invalid boolean `$key`"))
                "awayAfterSecs" -> {
                    val secs = (value as? Number)?.toInt() ?: throw IllegalArgumentException("invalid awayAfterSecs")
                    if (secs !in 5..3600) throw IllegalArgumentException("awayAfterSecs must be in 5..3600")
                    next.put("awayAfterSecs", secs)
                }
                "heldEscalationSecs" -> {
                    val secs = (value as? Number)?.toInt() ?: throw IllegalArgumentException("invalid heldEscalationSecs")
                    if (secs !in 0..300) throw IllegalArgumentException("heldEscalationSecs must be in 0..300")
                    next.put("heldEscalationSecs", secs)
                }
                "quietHours" -> {
                    val qhPatch = value as? JSONObject ?: throw IllegalArgumentException("invalid quietHours")
                    val qh = next.optJSONObject("quietHours")?.let { JSONObject(it.toString()) }
                        ?: JSONObject().put("enabled", false).put("start", "22:00").put("end", "08:00")
                    val qKeys = qhPatch.keys()
                    while (qKeys.hasNext()) { val qk = qKeys.next(); val qv = qhPatch.get(qk); if (qv == JSONObject.NULL) qh.remove(qk) else qh.put(qk, qv) }
                    next.put("quietHours", qh)
                }
                else -> if (value == JSONObject.NULL) next.remove(key) else next.put(key, value)
            }
        }
        return next
    }

    private object FallbackDiagnosticsRedactor : RustDiagnosticsRedactorBinding {
        private val AUTH_HEADER_REGEX = Regex("""(?i)\b(Authorization\s*:\s*)(?:Bearer|Basic|Token)\s+\S+""")
        private val JWT_REGEX = Regex("""\beyJ[A-Za-z0-9_-]{4,}\.[A-Za-z0-9_-]{4,}\.[A-Za-z0-9_-]{4,}\b""")
        private val PROVIDER_KEY_REGEX = Regex("""\b(?:sk-[A-Za-z0-9_-]{12,}|gh[pou]_[A-Za-z0-9]{12,}|xox[baprs]-[A-Za-z0-9-]{10,}|AIza[A-Za-z0-9_-]{20,})\b""")
        private val QUERY_SECRET_REGEX = Regex("""(?i)([?&](?:access_token|refresh_token|id_token|token|api_key|apikey|secret|password|auth)=)[^&\s#]+""")
        private val SENSITIVE_KEY_TOKENS = listOf("token", "secret", "password", "passwd", "apikey", "api_key", "authorization", "cookie", "private_key", "credential")

        override fun redactDiagnosticsText(text: String): String {
            var out = truncateUtf8(text, MAX_DIAGNOSTICS_BYTES)
            out = AUTH_HEADER_REGEX.replace(out) { "${it.groupValues[1]}$REDACTION_MARKER" }
            out = JWT_REGEX.replace(out, REDACTION_MARKER)
            out = PROVIDER_KEY_REGEX.replace(out, REDACTION_MARKER)
            return QUERY_SECRET_REGEX.replace(out) { "${it.groupValues[1]}$REDACTION_MARKER" }
        }

        override fun redactDiagnosticsJson(rawJson: String): String {
            val bounded = truncateUtf8(rawJson, MAX_DIAGNOSTICS_BYTES)
            runCatching { JSONObject(bounded) }.getOrNull()?.let { return scrubObject(it).toString() }
            runCatching { JSONArray(bounded) }.getOrNull()?.let { return scrubArray(it).toString() }
            return redactDiagnosticsText(bounded)
        }

        private fun scrubObject(obj: JSONObject): JSONObject = JSONObject().apply {
            val keys = obj.keys()
            while (keys.hasNext()) {
                val key = keys.next()
                val lower = key.lowercase(Locale.US)
                put(redactDiagnosticsText(key), if (SENSITIVE_KEY_TOKENS.any(lower::contains)) REDACTION_MARKER else scrubValue(obj.get(key)))
            }
        }

        private fun scrubArray(arr: JSONArray): JSONArray = JSONArray().apply {
            for (i in 0 until arr.length()) put(scrubValue(arr.get(i)))
        }

        private fun scrubValue(value: Any?): Any = when (value) {
            null, JSONObject.NULL -> JSONObject.NULL
            is JSONObject -> scrubObject(value)
            is JSONArray -> scrubArray(value)
            is String -> if (value == REDACTION_MARKER) value else redactDiagnosticsText(value)
            else -> value
        }

        private fun truncateUtf8(raw: String, maxBytes: Int): String {
            val bytes = raw.toByteArray(Charsets.UTF_8)
            if (bytes.size <= maxBytes) return raw
            var len = maxBytes
            while (len > 0 && (bytes[len].toInt() and 0xC0) == 0x80) len--
            return String(bytes, 0, len, Charsets.UTF_8)
        }
    }
}
