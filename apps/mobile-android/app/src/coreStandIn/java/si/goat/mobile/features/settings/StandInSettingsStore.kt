package si.goat.mobile.features.settings

import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.features.settings.RustWave2SettingsAdapter.SCHEMA_VERSION
import si.goat.mobile.features.settings.RustWave2SettingsAdapter.isPlainLine
import si.goat.mobile.features.settings.RustWave2SettingsAdapter.mergeNotificationsRoot
import si.goat.mobile.features.settings.RustWave2SettingsAdapter.requireIntegralLong

internal object StandInSettingsStore {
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
    private const val MAX_REDACT_DEPTH = 32
    private val NODE_ID_REGEX = Regex("""^[A-Za-z0-9][A-Za-z0-9._-]{0,255}$""")
    private val WEBHOOK_SECRET_KEYS = setOf("webhookSecretOnce", "webhookSecret", "secretOnce", "token")

    private data class EnvBucket(var revision: Long = 0L, val sections: LinkedHashMap<RustSettingsSection, JSONObject> = LinkedHashMap())

    class FallbackSettingsSuiteStoreBinding : RustSettingsSuiteStoreBinding {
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

}
