package si.goat.mobile.features.settings

import org.json.JSONArray
import org.json.JSONObject
import org.json.JSONTokener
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
    private const val MAX_JSON_BYTES = 64 * 1024
    private const val MAX_MACHINE_ID_BYTES = 128
    private const val MAX_LOCALE_BYTES = 32

    @Volatile private var factoryOverride: ((String?) -> RustPreferencesStoreBinding)? = null
    internal fun setFactoryOverrideForTests(factory: ((String?) -> RustPreferencesStoreBinding)?) { factoryOverride = factory }
    internal fun resetForTests() { factoryOverride = null }

    fun open(rawJson: String? = null): RustPreferencesStoreBinding {
        factoryOverride?.let { return it(rawJson) }
        return Wave2DirectCorePlatformUniFfi.openPreferencesStore(rawJson)
            ?: FallbackPreferencesStoreBinding(rawJson)
    }

    private class FallbackPreferencesStoreBinding(rawJson: String?) : RustPreferencesStoreBinding {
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
    private const val MAX_ENVIRONMENTS = 64
    private const val MAX_PAYLOAD_JSON_BYTES = 2 * 1024 * 1024
    private const val MAX_PROACTIVE_ACTION_BYTES = 256 * 1024
    private const val MAX_BOT_NOTES_TEXT_BYTES = 256 * 1024
    private const val MAX_ID_UTF16 = 256
    private const val MAX_WEBHOOK_TEST_BODY_CHARS = 65_536
    private const val MAX_APP_EVENT_TEST_TEXT_CHARS = 8_000
    private const val MAX_CONTROL_REASON_UTF16 = 512
    private const val MAX_CWD_UTF16 = 4_096
    private const val MAX_FLEET_HOSTS = 256
    private const val MAX_EXTRA_KEYS = 64
    private const val MAX_REDACT_DEPTH = 32
    private val NODE_ID_REGEX = Regex("""^[A-Za-z0-9][A-Za-z0-9._-]{0,255}$""")
    private val HH_MM_REGEX = Regex("""^(?:[01]\d|2[0-3]):[0-5]\d$""")
    private val WEBHOOK_SECRET_KEYS = setOf("webhookSecretOnce", "webhookSecret", "secretOnce", "token")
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
            ?: FallbackSettingsSuiteStoreBinding()
    }

    fun redactDiagnosticsText(text: String): String {
        redactorOverride?.let { return it.redactDiagnosticsText(text) }
        return Wave2DirectCorePlatformUniFfi.wireRedactDiagnosticsText(text)
            ?: FallbackDiagnosticsRedactor.redactDiagnosticsText(text)
    }

    fun redactDiagnosticsJson(rawJson: String): String {
        redactorOverride?.let { return it.redactDiagnosticsJson(rawJson) }
        return Wave2DirectCorePlatformUniFfi.wireRedactDiagnosticsJson(rawJson)
            ?: FallbackDiagnosticsRedactor.redactDiagnosticsJson(rawJson)
    }

    /** Pure detached merge helper used before RPC dispatch so store state is never mutated on RPC failure. */
    internal fun previewMergedNotificationsJson(current: JSONObject, patch: JSONObject): JSONObject =
        mergeNotificationsRoot(JSONObject(current.toString()), patch)

    private data class EnvBucket(var revision: Long = 0L, val sections: LinkedHashMap<RustSettingsSection, JSONObject> = LinkedHashMap())

    private class FallbackSettingsSuiteStoreBinding : RustSettingsSuiteStoreBinding {
        private val lock = Any()
        private val envs = LinkedHashMap<String, EnvBucket>()

        override fun schemaVersion(): Int = SCHEMA_VERSION
        override fun listEnvironments(): List<String> = synchronized(lock) { envs.keys.sorted() }
        override fun revision(environmentId: String): Long = synchronized(lock) { envs[requireEntityId("environmentId", environmentId)]?.revision ?: 0L }
        override fun removeEnvironment(environmentId: String): Boolean = synchronized(lock) { envs.remove(requireEntityId("environmentId", environmentId)) != null }

        override fun hydrateSectionJson(environmentId: String, section: RustSettingsSection, payloadJson: String): RustSettingsSnapshotEnvelope = synchronized(lock) {
            val id = requireEntityId("environmentId", environmentId)
            val obj = parseObjectPayload(payloadJson)
            if (section == RustSettingsSection.NOTIFICATIONS) return@synchronized mergeNotificationPreferencesJson(id, payloadJson)
            val bucket = getOrCreateEnv(id)
            val normalized = when (section) {
                RustSettingsSection.SKILLS -> obj.optJSONObject("globalSkills") ?: obj
                RustSettingsSection.FLEET_UPDATE -> obj.optJSONObject("fleetUpdateCheck") ?: obj
                RustSettingsSection.WEBHOOKS -> redactWebhookSecrets(obj, 0) as? JSONObject ?: JSONObject()
                else -> obj
            }
            bucket.sections[section] = JSONObject(normalized.toString())
            bucket.revision += 1L
            sectionEnvelope(id, section, bucket)
        }

        override fun mergeNotificationPreferencesJson(environmentId: String, patchJson: String): RustSettingsSnapshotEnvelope = synchronized(lock) {
            val id = requireEntityId("environmentId", environmentId)
            val root = parseObjectPayload(patchJson)
            val current = envs[id]?.sections?.get(RustSettingsSection.NOTIFICATIONS)?.let { JSONObject(it.toString()) } ?: defaultNotificationsJson()
            val merged = mergeNotificationsRoot(current, root)
            val bucket = getOrCreateEnv(id)
            bucket.sections[RustSettingsSection.NOTIFICATIONS] = merged
            bucket.revision += 1L
            sectionEnvelope(id, RustSettingsSection.NOTIFICATIONS, bucket)
        }

        override fun snapshotEnvironmentJson(environmentId: String): RustSettingsSnapshotEnvelope = synchronized(lock) {
            val id = requireEntityId("environmentId", environmentId)
            val bucket = envs[id]
            val rev = bucket?.revision ?: 0L
            val out = JSONObject().put("schemaVersion", SCHEMA_VERSION).put("environmentId", id).put("revision", rev)
                .put("notifications", bucket?.sections?.get(RustSettingsSection.NOTIFICATIONS) ?: defaultNotificationsJson())
            bucket?.sections?.forEach { (sec, value) -> if (sec != RustSettingsSection.NOTIFICATIONS) out.put(sec.snapshotKey, JSONObject(value.toString())) }
            RustSettingsSnapshotEnvelope(SCHEMA_VERSION, id, rev, out.toString())
        }

        override fun snapshotSectionJson(environmentId: String, section: RustSettingsSection): RustSettingsSnapshotEnvelope = synchronized(lock) {
            val id = requireEntityId("environmentId", environmentId)
            sectionEnvelope(id, section, envs[id] ?: EnvBucket())
        }

        override fun buildRotateWebhookToken(reqId: String, clientRequestId: String, scheduledTaskId: String) =
            frame("rotate_webhook_token", reqId, clientRequestId) { put("scheduledTaskId", requireEntityId("scheduledTaskId", scheduledTaskId)) }

        override fun buildListWebhookDeliveries(reqId: String, clientRequestId: String, scheduledTaskId: String, deliveryId: String?) =
            frame("list_webhook_deliveries", reqId, clientRequestId) {
                put("scheduledTaskId", requireEntityId("scheduledTaskId", scheduledTaskId))
                deliveryId?.let { put("deliveryId", requireEntityId("deliveryId", it)) }
            }

        override fun buildReplayWebhookDelivery(reqId: String, clientRequestId: String, scheduledTaskId: String, deliveryId: String) =
            frame("replay_webhook_delivery", reqId, clientRequestId) {
                put("scheduledTaskId", requireEntityId("scheduledTaskId", scheduledTaskId))
                put("deliveryId", requireEntityId("deliveryId", deliveryId))
            }

        override fun buildTestWebhookTask(reqId: String, clientRequestId: String, scheduledTaskId: String, body: String?) =
            frame("test_webhook_task", reqId, clientRequestId) {
                put("scheduledTaskId", requireEntityId("scheduledTaskId", scheduledTaskId))
                body?.let {
                    if (it.length > MAX_WEBHOOK_TEST_BODY_CHARS) throw IllegalArgumentException("body exceeds $MAX_WEBHOOK_TEST_BODY_CHARS chars")
                    put("body", it)
                }
            }

        override fun buildListAppEventCatalog(reqId: String, clientRequestId: String) =
            frame("list_app_event_catalog", reqId, clientRequestId) {}

        override fun buildListAppEventAttempts(reqId: String, clientRequestId: String, scheduledTaskId: String) =
            frame("list_app_event_attempts", reqId, clientRequestId) { put("scheduledTaskId", requireEntityId("scheduledTaskId", scheduledTaskId)) }

        override fun buildTestAppEventTask(reqId: String, clientRequestId: String, scheduledTaskId: String, text: String?) =
            frame("test_app_event_task", reqId, clientRequestId) {
                put("scheduledTaskId", requireEntityId("scheduledTaskId", scheduledTaskId))
                text?.let {
                    if (it.length > MAX_APP_EVENT_TEST_TEXT_CHARS) throw IllegalArgumentException("text exceeds $MAX_APP_EVENT_TEST_TEXT_CHARS chars")
                    put("text", it)
                }
            }

        override fun buildListComputerUseApps(reqId: String, clientRequestId: String, threadId: String, machine: RustSettingsMachineRef?) =
            frame("list_computer_use_apps", reqId, clientRequestId) { put("threadId", requireEntityId("threadId", threadId)); putMachine(machine) }

        override fun buildResumeComputerUse(reqId: String, clientRequestId: String, machine: RustSettingsMachineRef?) =
            frame("resume_computer_use", reqId, clientRequestId) { putMachine(machine) }

        override fun buildStopComputerUse(reqId: String, clientRequestId: String, reason: String?, machine: RustSettingsMachineRef?) =
            frame("stop_computer_use", reqId, clientRequestId) {
                reason?.let { put("reason", requireTrimmedLine("reason", it, MAX_CONTROL_REASON_UTF16)) }
                putMachine(machine)
            }

        override fun buildRevokeComputerUseApp(reqId: String, clientRequestId: String, threadId: String, app: String, machine: RustSettingsMachineRef?) =
            frame("revoke_computer_use_app", reqId, clientRequestId) {
                put("threadId", requireEntityId("threadId", threadId))
                put("app", requireTrimmedLine("app", app, MAX_ID_UTF16))
                putMachine(machine)
            }

        override fun buildComputerUsePermissions(reqId: String, clientRequestId: String, machine: RustSettingsMachineRef?) =
            frame("computer_use_permissions", reqId, clientRequestId) { putMachine(machine) }

        override fun buildRescanGlobalSkills(reqId: String, clientRequestId: String, threadId: String?, machine: RustSettingsMachineRef?, cwd: String?, includeBuiltIn: Boolean?) =
            frame("rescan_global_skills", reqId, clientRequestId) {
                threadId?.let { put("threadId", requireEntityId("threadId", it)) }
                putMachine(machine)
                cwd?.let { put("cwd", requireTrimmedLine("cwd", it, MAX_CWD_UTF16)) }
                includeBuiltIn?.let { put("includeBuiltIn", it) }
            }

        override fun buildListBotNotes(reqId: String, clientRequestId: String, botId: String) =
            frame("list_bot_notes", reqId, clientRequestId) { put("botId", requireEntityId("botId", botId)) }

        override fun buildWriteBotNotes(reqId: String, clientRequestId: String, botId: String, text: String, expectedRevision: String?) =
            frame("write_bot_notes", reqId, clientRequestId) {
                put("botId", requireEntityId("botId", botId))
                if (text.toByteArray(Charsets.UTF_8).size > MAX_BOT_NOTES_TEXT_BYTES) throw IllegalArgumentException("text exceeds $MAX_BOT_NOTES_TEXT_BYTES bytes")
                put("text", text)
                expectedRevision?.let { put("expectedRevision", requireEntityId("expectedRevision", it)) }
            }

        override fun buildFleetUpdateCheck(reqId: String, clientRequestId: String, includeRuntimes: Boolean?, force: Boolean?, hosts: List<String>?) =
            frame("fleet_update_check", reqId, clientRequestId) {
                includeRuntimes?.let { put("includeRuntimes", it) }
                force?.let { put("force", it) }
                hosts?.let { list ->
                    if (list.size > MAX_FLEET_HOSTS) throw IllegalArgumentException("hosts exceeds $MAX_FLEET_HOSTS")
                    put("hosts", JSONArray(list.map { requireEntityId("hosts", it) }))
                }
            }

        override fun buildReadAppearance(reqId: String, clientRequestId: String) =
            frame("read_appearance", reqId, clientRequestId) {}

        override fun buildProactiveActionJson(reqId: String, clientRequestId: String, actionJson: String): RustSettingsFrameEnvelope {
            if (actionJson.toByteArray(Charsets.UTF_8).size > MAX_PROACTIVE_ACTION_BYTES) {
                throw IllegalArgumentException("actionJson exceeds $MAX_PROACTIVE_ACTION_BYTES bytes")
            }
            val actionObj = validateProactiveAction(parseStrictJsonObject(actionJson))
            return frame("proactive_action", reqId, clientRequestId) { put("action", actionObj) }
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
        val validReq = requireFrameId("reqId", reqId)
        val validCid = requireFrameId("clientRequestId", clientRequestId)
        val obj = JSONObject().put("type", type).put("reqId", validReq).put("clientRequestId", validCid).apply(fill)
        return RustSettingsFrameEnvelope(SCHEMA_VERSION, type, validReq, validCid, obj.toString())
    }

    private fun JSONObject.putMachine(machine: RustSettingsMachineRef?) {
        if (machine == null) return
        if (!NODE_ID_REGEX.matches(machine.nodeId)) throw IllegalArgumentException("invalid machine.nodeId")
        val trimmedName = machine.name.trim()
        if (trimmedName.isEmpty() || trimmedName.length > MAX_ID_UTF16 || !isPlainLine(trimmedName)) throw IllegalArgumentException("invalid machine.name")
        put("machine", JSONObject().put("nodeId", machine.nodeId).put("name", trimmedName))
    }

    private fun isPlainLine(s: String): Boolean = !s.any { it.isISOControl() || it == '\u2028' || it == '\u2029' }

    private fun requireFrameId(field: String, raw: String): String {
        if (raw.isEmpty() || raw.length > MAX_ID_UTF16 || !isPlainLine(raw)) throw IllegalArgumentException("invalid field `$field`")
        return raw
    }

    private fun requireEntityId(field: String, raw: String): String {
        if (raw.isEmpty() || raw.length > MAX_ID_UTF16 || raw.trim().isEmpty() || !isPlainLine(raw)) {
            throw IllegalArgumentException("invalid field `$field`")
        }
        return raw
    }

    private fun requireTrimmedLine(field: String, raw: String, maxUtf16: Int): String {
        if (raw.isEmpty() || raw.length > maxUtf16 || raw.trim() != raw || !isPlainLine(raw)) {
            throw IllegalArgumentException("invalid field `$field`")
        }
        return raw
    }

    private fun parseObjectPayload(raw: String): JSONObject {
        if (raw.toByteArray(Charsets.UTF_8).size > MAX_PAYLOAD_JSON_BYTES) throw IllegalArgumentException("payload exceeds $MAX_PAYLOAD_JSON_BYTES bytes")
        return parseStrictJsonObject(raw)
    }

    private fun validateProactiveAction(obj: JSONObject): JSONObject {
        val action = obj.opt("action") as? String ?: throw IllegalArgumentException("actionJson requires string `action` discriminator")
        val allowed = when (action) {
            "get_status" -> setOf("action")
            "list_briefings", "list_audit" -> setOf("action", "limit")
            "run_now" -> setOf("action", "forceIncludeRecent")
            "dismiss_briefing", "mark_briefing_read" -> setOf("action", "briefingId")
            "snooze_item" -> setOf("action", "causeKey", "untilMs")
            "mute_source" -> setOf("action", "kind", "sourceId", "muted")
            "prepare_draft_send", "discard_draft" -> setOf("action", "draftId")
            "send_draft" -> setOf("action", "draftId", "approvalNonce", "expectedChannelId", "expectedThreadTs", "text", "approvedTextSha256")
            "update_discord_token" -> setOf("action", "token")
            else -> throw IllegalArgumentException("actionJson contains unsupported proactive action")
        }
        val keys = obj.keys()
        while (keys.hasNext()) if (keys.next() !in allowed) throw IllegalArgumentException("actionJson contains unknown field for proactive action")
        when (action) {
            "list_briefings", "list_audit" -> obj.opt("limit")?.takeIf { it != JSONObject.NULL }?.let { requireIntegralLong(it, "action.limit", 0L..Int.MAX_VALUE.toLong()) }
            "run_now" -> obj.opt("forceIncludeRecent")?.takeIf { it != JSONObject.NULL }?.let { if (it !is Boolean) throw IllegalArgumentException("invalid action.forceIncludeRecent") }
            "dismiss_briefing", "mark_briefing_read" -> requireEntityId("action.briefingId", obj.opt("briefingId") as? String ?: throw IllegalArgumentException("missing action.briefingId"))
            "snooze_item" -> {
                requireEntityId("action.causeKey", obj.opt("causeKey") as? String ?: throw IllegalArgumentException("missing action.causeKey"))
                requireIntegralLong(obj.opt("untilMs"), "action.untilMs", 0L..Long.MAX_VALUE)
            }
            "mute_source" -> {
                if (obj.opt("kind") !is String) throw IllegalArgumentException("invalid action.kind")
                requireEntityId("action.sourceId", obj.opt("sourceId") as? String ?: throw IllegalArgumentException("missing action.sourceId"))
                if (obj.opt("muted") !is Boolean) throw IllegalArgumentException("invalid action.muted")
            }
            "prepare_draft_send", "discard_draft" -> requireEntityId("action.draftId", obj.opt("draftId") as? String ?: throw IllegalArgumentException("missing action.draftId"))
            "send_draft" -> {
                requireEntityId("action.draftId", obj.opt("draftId") as? String ?: throw IllegalArgumentException("missing action.draftId"))
                requireEntityId("action.approvalNonce", obj.opt("approvalNonce") as? String ?: throw IllegalArgumentException("missing action.approvalNonce"))
                requireEntityId("action.expectedChannelId", obj.opt("expectedChannelId") as? String ?: throw IllegalArgumentException("missing action.expectedChannelId"))
                obj.opt("expectedThreadTs")?.takeIf { it != JSONObject.NULL }?.let { requireEntityId("action.expectedThreadTs", it as? String ?: throw IllegalArgumentException("invalid action.expectedThreadTs")) }
                val text = obj.opt("text") as? String ?: throw IllegalArgumentException("missing action.text")
                if (text.isEmpty() || text.toByteArray(Charsets.UTF_8).size > MAX_BOT_NOTES_TEXT_BYTES) throw IllegalArgumentException("invalid action.text")
                requireEntityId("action.approvedTextSha256", obj.opt("approvedTextSha256") as? String ?: throw IllegalArgumentException("missing action.approvedTextSha256"))
            }
            "update_discord_token" -> obj.opt("token")?.takeIf { it != JSONObject.NULL }?.let { raw ->
                val tok = raw as? String ?: throw IllegalArgumentException("invalid action.token")
                if (tok.isEmpty() || tok.toByteArray(Charsets.UTF_8).size > 4096 || !isPlainLine(tok)) {
                    throw IllegalArgumentException("action.token must be a non-empty single-line token within 4096 bytes")
                }
            }
        }
        return obj
    }

    private fun redactWebhookSecrets(value: Any?, depth: Int): Any {
        if (depth >= MAX_REDACT_DEPTH) return JSONObject.NULL
        return when (value) {
            null, JSONObject.NULL -> JSONObject.NULL
            is JSONArray -> JSONArray().apply { for (i in 0 until value.length()) put(redactWebhookSecrets(value.get(i), depth + 1)) }
            is JSONObject -> {
                val cleaned = JSONObject()
                var strippedAny = false
                var strippedOnce = false
                val keys = value.keys()
                while (keys.hasNext()) {
                    val k = keys.next()
                    val v = value.get(k)
                    if (k in WEBHOOK_SECRET_KEYS) {
                        if (v != JSONObject.NULL && (v !is String || v.isNotEmpty())) {
                            strippedAny = true
                            if (k == "webhookSecretOnce") strippedOnce = true
                        }
                        continue
                    }
                    cleaned.put(k, redactWebhookSecrets(v, depth + 1))
                }
                if (strippedAny) cleaned.put("hasRotatedSecret", true)
                if (strippedOnce) cleaned.put("secretAlreadyRevealed", true)
                cleaned
            }
            else -> value
        }
    }

    private fun defaultNotificationsJson(): JSONObject = JSONObject()
        .put("turnCompleteMode", "unfocused")
        .put("phoneOnlyWhenAway", false)
        .put("awayAfterSecs", 60)
        .put("heldEscalationSecs", 30)
        .put("muteExemptNeedsYou", true)

    private fun mergeNotificationsRoot(base: JSONObject, root: JSONObject): JSONObject {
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

    private fun requireIntegralLong(value: Any?, field: String, range: LongRange): Long {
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
