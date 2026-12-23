package si.goat.mobile.features.bots

import java.time.DayOfWeek
import java.time.Instant
import java.util.Locale
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.ffi.Wave2DirectRichAndMediaUniFfi
import si.goat.mobile.features.bots.chat.GoatBotChatTab
import si.goat.mobile.features.bots.chat.GoatBotRoutine
import si.goat.mobile.features.bots.chat.GoatBotRoutineFormat
import si.goat.mobile.features.bots.chat.GoatBotRoutineRecentRun
import si.goat.mobile.features.bots.chat.GoatBotRoutineSchedule

data class FfiBotSessionEnvelope(val schemaVersion: Int, val payloadJson: String)

/**
 * Zero-reflection, R8-safe Wave-2 adapter mirroring Rust UniFFI `BotSessionStoreHandle`
 * (`origin/goat2_rust_wave2_base:crates/goat2-client-ffi/src/domains_parity_ffi/bot_session.rs`).
 */
interface RustWave2BotSessionAdapter {
    fun schemaVersion(): Int
    fun hydrateHotShellBotsJson(scopeKey: String, payloadJson: String, nowMs: Long): FfiBotSessionEnvelope
    fun setHostStateJson(payloadJson: String): FfiBotSessionEnvelope
    fun ingestHostFrameJson(environmentId: String, rawFrameJson: String, nowMs: Long): FfiBotSessionEnvelope
    fun applyBotChatTabResponseJson(environmentId: String, rawResponseJson: String, nowMs: Long): FfiBotSessionEnvelope
    fun ingestRoutinesJson(environmentId: String, rawJson: String): FfiBotSessionEnvelope
    fun ingestThreadPageJson(environmentId: String, threadId: String, rawPageJson: String, canOperate: Boolean): FfiBotSessionEnvelope
    fun selectChatTab(environmentId: String, botId: String, threadId: String): FfiBotSessionEnvelope
    fun isBotsSyncing(scopeKey: String): Boolean
    fun projectRoster(scopeKey: String, nowMs: Long): FfiBotSessionEnvelope
    fun projectBotSession(environmentId: String, botId: String): FfiBotSessionEnvelope
    fun projectRoutines(environmentId: String, botId: String? = null): FfiBotSessionEnvelope
    fun projectApprovals(environmentId: String, threadId: String): FfiBotSessionEnvelope
    fun buildClientFrameJson(requestJson: String): FfiBotSessionEnvelope

    companion object {
        const val SCHEMA_VERSION: Int = 1
        const val ALL_ENVIRONMENTS_SCOPE: String = "__all__"

        @Volatile
        var factory: () -> RustWave2BotSessionAdapter = {
            Wave2DirectRichAndMediaUniFfi.createBotSessionStore() ?: LocalWave2BotSessionAdapter()
        }
        fun create(): RustWave2BotSessionAdapter = factory()

        /**
         * Fast allocation-free filter that skips non-bot coding thread `card_changed` / `cards_changed`
         * frames before crossing JNI or allocating a [JSONObject], forwarding only bot lifecycle
         * frames (`bot_*`, `phone_hello`, `cards_reset`, `cards_caught_up`) and bot-related cards.
         */
        internal fun shouldForwardFrameToBotSession(rawFrameJson: String): Boolean {
            val topType = si.goat.mobile.core.ffi.UniFFIPenSocketProxy.extractTopLevelFrameType(rawFrameJson)
                ?: return true
            return when (topType) {
                "bot_roster",
                "bot_changed",
                "bot_removed",
                "bots_changed",
                "bots_reset",
                "bot_profiles",
                "list_bots_result",
                "phone_hello",
                "cards_reset",
                "cards_caught_up",
                "card_removed",
                "thread_reset",
                "thread_event",
                "thread_event_batch",
                "request.opened",
                "request_opened",
                "request.resolved",
                "request_resolved",
                "error",
                -> true
                "card_changed",
                "cards_changed",
                -> rawFrameJson.contains("\"botSession\"") ||
                    rawFrameJson.contains("\"botId\"") ||
                    rawFrameJson.contains("\"bot_id\"") ||
                    rawFrameJson.contains("\"botWorkKind\"") ||
                    rawFrameJson.contains("goat-bot-session:") ||
                    rawFrameJson.contains("channel-bot:") ||
                    rawFrameJson.contains("channel-member-bot:")
                else -> false
            }
        }

        internal fun skippedFrameEnvelope(rawFrameJson: String): FfiBotSessionEnvelope {
            val topType = si.goat.mobile.core.ffi.UniFFIPenSocketProxy.extractTopLevelFrameType(rawFrameJson)
                .orEmpty()
            return FfiBotSessionEnvelope(
                SCHEMA_VERSION,
                JSONObject()
                    .put("schemaVersion", SCHEMA_VERSION)
                    .put("type", topType)
                    .put("skipped", true)
                    .toString(),
            )
        }

        internal fun decodeRoutinesEnvelope(envelope: FfiBotSessionEnvelope): List<GoatBotRoutine> {
            val arr = runCatching { JSONObject(envelope.payloadJson).optJSONArray("routines") }.getOrNull() ?: return emptyList()
            return buildList(arr.length()) {
                for (i in 0 until arr.length()) {
                    val r = arr.optJSONObject(i) ?: continue
                    val id = r.string("scheduledTaskId") ?: r.string("id") ?: continue
                    val lastRun = r.optJSONObject("lastRun")
                    val status = (r.string("lastRunStatus") ?: lastRun?.string("status"))?.lowercase(Locale.ROOT)
                    val lastLabel = lastRun?.string("statusLabel") ?: when (status) {
                        "succeeded" -> "Completed"; "failed" -> "Failed"; "running" -> "Running"
                        "never", null, "" -> r.string("lastRunLabel")
                        else -> status.replaceFirstChar { it.uppercaseChar() }
                    }
                    val nextMs = parseIsoTimestamp(r.string("nextRunAt")) ?: r.optLong("nextRunAtMillis", -1L).takeIf { it > 0L }
                    val lastMs = parseIsoTimestamp(r.string("lastRunAt")) ?: parseIsoTimestamp(lastRun?.string("completedAt"))
                        ?: parseIsoTimestamp(lastRun?.string("requestedAt")) ?: r.optLong("lastRunAtMillis", -1L).takeIf { it > 0L }
                    val lastFailed = status == "failed" || lastRun?.optBoolean("dispatchFailed", false) == true || r.optBoolean("lastFailed", false)
                    val statusUnconfirmed = status in UNCONFIRMED_RUN_STATUSES
                    val replyText = lastRun?.string("replyText")
                    val replyAsError = replyText?.takeIf { text ->
                        lastFailed || statusUnconfirmed || GoatBotRoutineFormat.isUnconfirmedMessage(text.lowercase(Locale.ROOT))
                    }
                    val lastError = r.string("lastRunError") ?: lastRun?.string("error") ?: r.string("lastError") ?: replyAsError
                    val unconfirmed = statusUnconfirmed ||
                        GoatBotRoutineFormat.isUnconfirmedMessage(lastError?.lowercase(Locale.ROOT).orEmpty())
                    val effectiveLabel = if (unconfirmed) "Unconfirmed" else lastLabel
                    val recentRuns = decodeRecentRuns(r.optJSONArray("recentRuns"))
                    add(
                        GoatBotRoutine(
                            id = id, title = r.optString("title"), prompt = r.optString("prompt"),
                            enabled = r.optBoolean("enabled", true), schedule = decodeRoutineSchedule(r.optJSONObject("schedule")),
                            nextRunAtMillis = nextMs, lastRunAtMillis = lastMs, lastRunLabel = effectiveLabel,
                            lastFailed = lastFailed && !unconfirmed, lastError = lastError,
                            workTrigger = r.optBoolean("isWorkTrigger", false) || r.string("routineMode") == "work_trigger",
                            recentRuns = recentRuns,
                            recentRunsIncomplete = r.optBoolean("recentRunsIncomplete", false),
                        ),
                    )
                }
            }
        }

        private val UNCONFIRMED_RUN_STATUSES = setOf("unconfirmed", "interrupted", "rolled_back", "unknown")

        private fun decodeRecentRuns(arr: JSONArray?): List<GoatBotRoutineRecentRun> {
            if (arr == null || arr.length() == 0) return emptyList()
            return buildList(arr.length()) {
                for (i in 0 until arr.length()) {
                    val run = arr.optJSONObject(i) ?: continue
                    val firingId = run.string("firingId") ?: run.string("id") ?: "run-$i"
                    val status = run.string("status") ?: "unknown"
                    val lowerStatus = status.lowercase(Locale.ROOT)
                    val dispatchFailed = run.optBoolean("dispatchFailed", false)
                    val runReply = run.string("replyText")
                    val runError = run.string("error") ?: runReply?.takeIf { text ->
                        dispatchFailed ||
                            lowerStatus == "failed" ||
                            lowerStatus == "error" ||
                            lowerStatus in UNCONFIRMED_RUN_STATUSES ||
                            GoatBotRoutineFormat.isUnconfirmedMessage(text.lowercase(Locale.ROOT))
                    }
                    add(
                        GoatBotRoutineRecentRun(
                            firingId = firingId,
                            status = status,
                            quiet = run.optBoolean("quiet", false),
                            dispatchFailed = dispatchFailed,
                            requestedAtMillis = parseIsoTimestamp(run.string("requestedAt"))
                                ?: run.optLong("requestedAtMillis", -1L).takeIf { it > 0L },
                            completedAtMillis = parseIsoTimestamp(run.string("completedAt"))
                                ?: run.optLong("completedAtMillis", -1L).takeIf { it > 0L },
                            origin = run.string("origin"),
                            error = runError,
                        ),
                    )
                }
            }
        }

        private fun parseIsoTimestamp(iso: String?): Long? =
            iso?.trim()?.takeIf { it.isNotEmpty() }?.let { runCatching { Instant.parse(it).toEpochMilli() }.getOrNull() }

        internal fun decodeRoutineSchedule(obj: JSONObject?): GoatBotRoutineSchedule = when (obj?.string("type")?.lowercase(Locale.ROOT)) {
            "webhook", "app_event" -> GoatBotRoutineSchedule.Webhook
            "interval" -> GoatBotRoutineSchedule.Interval(obj.optLong("everyMs", 3_600_000L).coerceAtLeast(60_000L))
            "fixed_time" -> {
                val parts = obj.optString("timeOfDay", "09:00").split(':')
                val arr = obj.optJSONArray("weekdays")
                val days = buildSet {
                    if (arr != null) for (i in 0 until arr.length()) when (arr.optInt(i, -1)) {
                        0, 7 -> add(DayOfWeek.SUNDAY); 1 -> add(DayOfWeek.MONDAY); 2 -> add(DayOfWeek.TUESDAY)
                        3 -> add(DayOfWeek.WEDNESDAY); 4 -> add(DayOfWeek.THURSDAY); 5 -> add(DayOfWeek.FRIDAY)
                        6 -> add(DayOfWeek.SATURDAY)
                    }
                }
                GoatBotRoutineSchedule.Calendar(days, parts.getOrNull(0)?.toIntOrNull()?.coerceIn(0, 23) ?: 9, parts.getOrNull(1)?.toIntOrNull()?.coerceIn(0, 59) ?: 0)
            }
            else -> GoatBotRoutineSchedule.Calendar(emptySet(), 9, 0)
        }

        internal fun projectOpenTabs(profile: LiveBotProfile?): List<GoatBotChatTab> {
            val seen = LinkedHashSet<String>()
            val out = ArrayList<GoatBotChatTab>()
            profile?.session?.takeIf { it.isNotBlank() }?.let(LiveGoatBotFullSupport::stripRawThreadId)?.let { s ->
                if (seen.add(s)) out.add(GoatBotChatTab(s, "Chat 1", s, null))
            }
            profile?.chatTabs.orEmpty().forEachIndexed { idx, tab ->
                val tid = LiveGoatBotFullSupport.stripRawThreadId(tab.threadId)
                if (tab.closedAt.isNullOrBlank() && tid.isNotBlank() && seen.add(tid)) {
                    out.add(GoatBotChatTab(tab.tabId.ifBlank { tid }, tab.title.ifBlank { "Chat ${idx + 2}" }, tid, null))
                }
            }
            return out
        }
    }
}

private class LocalWave2BotSessionAdapter : RustWave2BotSessionAdapter {
    private data class HostState(val environmentId: String, val machineLabel: String, val isOnline: Boolean, val canOperate: Boolean, val canManageRoutines: Boolean, var rosterReady: Boolean = false)
    private data class BotRecord(val id: String, val environmentId: String, val name: String, val isMain: Boolean, val sessionThreadId: String?, val chatTabs: MutableList<JSONObject> = mutableListOf(), var activeTabThreadId: String? = null)

    private val lock = Any()
    private val hosts = LinkedHashMap<String, HostState>()
    private val botsByEnv = LinkedHashMap<String, LinkedHashMap<String, BotRecord>>()
    private val routinesByEnv = LinkedHashMap<String, List<JSONObject>>()
    private val approvalsByKey = LinkedHashMap<String, List<JSONObject>>()

    override fun schemaVersion(): Int = RustWave2BotSessionAdapter.SCHEMA_VERSION
    private fun checkVersion(obj: JSONObject) = require(obj.optInt("schemaVersion", 1) == 1) { "Unsupported schema version" }
    private fun env(payload: JSONObject) = FfiBotSessionEnvelope(1, payload.put("schemaVersion", 1).toString())

    override fun hydrateHotShellBotsJson(scopeKey: String, payloadJson: String, nowMs: Long): FfiBotSessionEnvelope {
        val root = JSONObject(payloadJson).also(::checkVersion)
        val arr = root.optJSONArray("bots") ?: JSONArray()
        var count = 0
        synchronized(lock) {
            for (i in 0 until arr.length()) {
                val b = arr.optJSONObject(i) ?: continue
                val id = b.string("id") ?: continue
                val envId = b.string("environmentId") ?: scopeKey.takeIf { it != RustWave2BotSessionAdapter.ALL_ENVIRONMENTS_SCOPE } ?: continue
                val envMap = botsByEnv.getOrPut(envId) { LinkedHashMap() }
                if (id !in envMap) {
                    envMap[id] = BotRecord(id, envId, b.optString("name", id), b.optBoolean("isMain", false), b.string("sessionThreadId"))
                    count++
                }
            }
        }
        return env(JSONObject().put("hydratedCount", count))
    }

    override fun setHostStateJson(payloadJson: String): FfiBotSessionEnvelope {
        val root = JSONObject(payloadJson).also(::checkVersion)
        val envId = root.string("environmentId")?.trim().orEmpty().also { require(it.isNotEmpty()) { "environmentId required" } }
        val syncing = synchronized(lock) {
            val prev = hosts[envId]
            val online = root.optBoolean("isOnline", false)
            hosts[envId] = HostState(envId, root.optString("machineLabel", prev?.machineLabel ?: envId), online, root.optBoolean("canOperate", true), root.optBoolean("canManageRoutines", true), if (online) prev?.rosterReady ?: false else false)
            isSyncingLocked(envId)
        }
        return env(JSONObject().put("environmentId", envId).put("isBotsSyncing", syncing))
    }

    override fun ingestHostFrameJson(environmentId: String, rawFrameJson: String, nowMs: Long): FfiBotSessionEnvelope {
        if (!RustWave2BotSessionAdapter.shouldForwardFrameToBotSession(rawFrameJson)) {
            return RustWave2BotSessionAdapter.skippedFrameEnvelope(rawFrameJson)
        }
        val frame = JSONObject(rawFrameJson)
        val type = frame.optString("type").lowercase(Locale.ROOT)
        synchronized(lock) {
            val envMap = botsByEnv.getOrPut(environmentId) { LinkedHashMap() }
            when (type) {
                "bot_roster", "phone_hello" -> frame.optJSONArray("bots")?.let { arr ->
                    envMap.clear()
                    for (i in 0 until arr.length()) arr.optJSONObject(i)?.let { upsertBotLocked(envMap, environmentId, it) }
                    hosts[environmentId]?.rosterReady = true
                }
                "bot_changed" -> { frame.optJSONObject("bot")?.let { upsertBotLocked(envMap, environmentId, it) }; hosts[environmentId]?.rosterReady = true }
                "bot_removed" -> frame.string("botId")?.let(envMap::remove)
                "cards_caught_up" -> hosts[environmentId]?.rosterReady = true
            }
        }
        return env(JSONObject().put("environmentId", environmentId).put("type", type))
    }

    private fun upsertBotLocked(envMap: MutableMap<String, BotRecord>, envId: String, obj: JSONObject) {
        val id = obj.string("id") ?: obj.string("botId") ?: return
        val prev = envMap[id]
        val tabs = mutableListOf<JSONObject>()
        val rawTabs = obj.optJSONArray("chatTabs")
        if (rawTabs != null) for (i in 0 until rawTabs.length()) rawTabs.optJSONObject(i)?.let(tabs::add)
        else if (prev != null) tabs.addAll(prev.chatTabs)
        envMap[id] = BotRecord(id, envId, obj.optString("name", prev?.name ?: id), obj.optBoolean("isMain", prev?.isMain ?: false), obj.string("sessionThreadId") ?: prev?.sessionThreadId, tabs, prev?.activeTabThreadId)
    }

    override fun applyBotChatTabResponseJson(environmentId: String, rawResponseJson: String, nowMs: Long): FfiBotSessionEnvelope {
        val root = JSONObject(rawResponseJson)
        return synchronized(lock) {
            val bot = botsByEnv[environmentId]?.get(root.string("botId") ?: "goat")
            root.string("threadId")?.let { bot?.activeTabThreadId = it }
            env(projectTabsLocked(bot))
        }
    }

    override fun ingestRoutinesJson(environmentId: String, rawJson: String): FfiBotSessionEnvelope {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: JSONObject()
        val arr = root.optJSONArray("scheduledTasks") ?: root.optJSONObject("value")?.optJSONArray("scheduledTasks") ?: root.optJSONArray("tasks") ?: JSONArray()
        val normalized = buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val r = arr.optJSONObject(i) ?: continue
                val id = r.string("scheduledTaskId") ?: r.string("id") ?: continue
                val lastRun = r.optJSONObject("lastRun")
                val status = (r.string("lastRunStatus") ?: lastRun?.string("status"))?.lowercase(Locale.ROOT)
                val label = when (status) { "succeeded" -> "Completed"; "failed" -> "Failed"; "running" -> "Running"; "never", null, "" -> r.string("lastRunLabel"); else -> status.replaceFirstChar { it.uppercaseChar() } }
                val nextMs = parseIsoMs(r.string("nextRunAt")) ?: r.optLong("nextRunAtMillis", -1L).takeIf { it > 0L }
                val lastMs = parseIsoMs(r.string("lastRunAt")) ?: parseIsoMs(lastRun?.string("completedAt")) ?: parseIsoMs(lastRun?.string("requestedAt")) ?: r.optLong("lastRunAtMillis", -1L).takeIf { it > 0L }
                add(
                    JSONObject().put("scheduledTaskId", id).put("environmentId", environmentId)
                        .put("projectId", r.optString("projectId", "")).put("title", r.optString("title"))
                        .put("prompt", r.optString("prompt")).put("enabled", r.optBoolean("enabled", true))
                        .put("freshSession", r.optBoolean("freshSession", false))
                        .put("isWorkTrigger", r.string("routineMode") == "work_trigger" || r.optBoolean("isWorkTrigger", false))
                        .put("schedule", r.optJSONObject("schedule") ?: JSONObject())
                        .put("lastRunStatus", status ?: "never")
                        .apply {
                            r.string("boundThreadId")?.let { put("boundThreadId", it) }
                            r.string("routineMode")?.let { put("routineMode", it) }
                            r.string("nextRunAt")?.let { put("nextRunAt", it) }
                            nextMs?.let { put("nextRunAtMillis", it) }
                            r.string("lastRunAt")?.let { put("lastRunAt", it) }
                            lastMs?.let { put("lastRunAtMillis", it) }
                            if (lastRun != null) put("lastRun", lastRun)
                            r.optJSONArray("recentRuns")?.let { put("recentRuns", it) }
                            if (r.optBoolean("recentRunsIncomplete", false)) put("recentRunsIncomplete", true)
                            label?.let { put("lastRunLabel", it) }
                            (r.string("lastRunError") ?: lastRun?.string("error") ?: r.string("lastError"))?.let { put("lastRunError", it) }
                        },
                )
            }
        }
        synchronized(lock) { routinesByEnv[environmentId] = normalized }
        return env(JSONObject().put("environmentId", environmentId).put("routines", JSONArray(normalized)))
    }

    override fun ingestThreadPageJson(environmentId: String, threadId: String, rawPageJson: String, canOperate: Boolean): FfiBotSessionEnvelope {
        val root = runCatching { JSONObject(rawPageJson) }.getOrNull() ?: JSONObject()
        val lines = root.optJSONArray("lines") ?: root.optJSONObject("page")?.optJSONArray("lines") ?: JSONArray()
        val pending = buildList {
            for (i in 0 until lines.length()) {
                val line = lines.optJSONObject(i) ?: continue
                val reqId = line.string("requestId") ?: line.string("approvalId") ?: continue
                if (line.optString("status", "pending").lowercase(Locale.ROOT) == "pending") {
                    add(JSONObject().put("requestId", reqId).put("kind", line.optString("kind", "command")).put("canOperate", canOperate))
                }
            }
        }
        synchronized(lock) { approvalsByKey["$environmentId::$threadId"] = pending }
        return env(JSONObject().put("environmentId", environmentId).put("threadId", threadId).put("approvals", JSONArray(pending)))
    }

    override fun selectChatTab(environmentId: String, botId: String, threadId: String): FfiBotSessionEnvelope = synchronized(lock) {
        val bot = botsByEnv[environmentId]?.get(botId) ?: error("Bot not found: $environmentId/$botId")
        bot.activeTabThreadId = threadId
        env(projectTabsLocked(bot))
    }

    override fun isBotsSyncing(scopeKey: String): Boolean = synchronized(lock) { isSyncingLocked(scopeKey) }
    private fun isSyncingLocked(scopeKey: String): Boolean =
        if (scopeKey == RustWave2BotSessionAdapter.ALL_ENVIRONMENTS_SCOPE) hosts.values.any { it.isOnline && !it.rosterReady }
        else hosts[scopeKey]?.let { it.isOnline && !it.rosterReady } ?: false

    override fun projectRoster(scopeKey: String, nowMs: Long): FfiBotSessionEnvelope = synchronized(lock) {
        val arr = JSONArray()
        val maps = if (scopeKey == RustWave2BotSessionAdapter.ALL_ENVIRONMENTS_SCOPE) botsByEnv.values else listOfNotNull(botsByEnv[scopeKey])
        for (m in maps) for (b in m.values) {
            arr.put(JSONObject().put("id", b.id).put("environmentId", b.environmentId).put("name", b.name).put("isMain", b.isMain).apply { b.sessionThreadId?.let { put("sessionThreadId", it) } })
        }
        env(JSONObject().put("scopeKey", scopeKey).put("isBotsSyncing", isSyncingLocked(scopeKey)).put("bots", arr))
    }

    override fun projectBotSession(environmentId: String, botId: String): FfiBotSessionEnvelope = synchronized(lock) {
        val bot = botsByEnv[environmentId]?.get(botId) ?: error("Bot not found: $environmentId/$botId")
        val tabs = projectTabsLocked(bot)
        val activeTid = tabs.optString("activeThreadId", "")
        env(
            JSONObject().put("environmentId", environmentId).put("botId", botId)
                .put("isBotsSyncing", isSyncingLocked(environmentId)).put("tabs", tabs)
                .put("routines", JSONArray(routinesByEnv[environmentId].orEmpty()))
                .put("approvals", JSONArray(approvalsByKey["$environmentId::$activeTid"].orEmpty())),
        )
    }

    override fun projectRoutines(environmentId: String, botId: String?): FfiBotSessionEnvelope = synchronized(lock) {
        env(JSONObject().put("environmentId", environmentId).apply { botId?.let { put("botId", it) } }.put("routines", JSONArray(routinesByEnv[environmentId].orEmpty())))
    }

    override fun projectApprovals(environmentId: String, threadId: String): FfiBotSessionEnvelope = synchronized(lock) {
        env(JSONObject().put("environmentId", environmentId).put("threadId", threadId).put("approvals", JSONArray(approvalsByKey["$environmentId::$threadId"].orEmpty())))
    }

    override fun buildClientFrameJson(requestJson: String): FfiBotSessionEnvelope {
        val req = JSONObject(requestJson).also(::checkVersion)
        val kind = req.string("kind")?.trim().orEmpty()
        val reqId = req.string("reqId")?.trim().orEmpty().also { require(it.isNotEmpty()) { "reqId must not be empty" } }
        val cid = req.string("clientRequestId")?.trim().orEmpty().also { require(it.isNotEmpty()) { "clientRequestId must not be empty" } }
        val params = JSONObject()
        val method: String
        when (kind) {
            "bot_chat_tab" -> {
                method = "bot_chat_tab"
                val action = req.optJSONObject("action") ?: error("action required")
                val op = action.string("op") ?: error("action.op required")
                if (op == "close") {
                    val tid = action.string("threadId") ?: error("threadId required")
                    val primary = action.string("sessionThreadId")
                    require(primary == null || tid != primary) { "Cannot close primary session thread $tid" }
                }
                params.put("botId", req.string("botId") ?: error("botId required"))
                    .put("action", JSONObject().put("op", op).apply { action.string("threadId")?.let { put("threadId", it) } })
            }
            "reset_bot_memory" -> { method = "reset_bot_memory"; params.put("botId", req.string("botId") ?: error("botId required")) }
            "clear_session" -> { method = "clear_session"; params.put("threadId", req.string("threadId") ?: error("threadId required")).apply { req.string("reason")?.let { put("reason", it) } } }
            "list_scheduled_tasks" -> { method = "list_scheduled_tasks"; req.string("projectId")?.let { params.put("projectId", it) } }
            "create_scheduled_task" -> {
                method = "create_scheduled_task"
                params.put("prompt", req.string("prompt") ?: error("prompt required"))
                req.string("title")?.let { params.put("title", it) }; req.optJSONObject("schedule")?.let { params.put("schedule", it) }
                req.string("notificationPolicy")?.let { params.put("notificationPolicy", it) }
                if (req.has("enabled")) params.put("enabled", req.optBoolean("enabled", true))
            }
            "update_scheduled_task" -> {
                method = "update_scheduled_task"
                params.put("scheduledTaskId", req.string("scheduledTaskId") ?: error("scheduledTaskId required"))
                for (k in listOf("title", "prompt", "enabled", "schedule", "boundThreadId", "gateScript", "gateTimeoutMs")) {
                    if (req.has(k)) params.put(k, req.opt(k) ?: JSONObject.NULL)
                }
            }
            "toggle_scheduled_task" -> { method = "toggle_scheduled_task"; params.put("scheduledTaskId", req.string("scheduledTaskId") ?: error("scheduledTaskId required")).put("enabled", req.optBoolean("enabled", false)) }
            "run_scheduled_task", "delete_scheduled_task" -> { method = kind; params.put("scheduledTaskId", req.string("scheduledTaskId") ?: error("scheduledTaskId required")) }
            "respond_approval" -> {
                method = "resolve_request"
                params.put("threadId", req.string("threadId") ?: error("threadId required"))
                    .put("requestId", req.string("requestId") ?: error("requestId required"))
                    .put("outcome", req.string("decision") ?: error("decision required"))
                req.string("optionId")?.let { params.put("optionId", it) }
                req.string("text")?.let { params.put("text", it) }
                req.optJSONObject("answers")?.let { params.put("answers", it) }
            }
            else -> error("Unsupported bot client frame kind: $kind")
        }
        val frame = JSONObject(params.toString()).put("type", method).put("reqId", reqId).put("clientRequestId", cid)
        return env(
            JSONObject().put("method", method).put("reqId", reqId).put("clientRequestId", cid)
                .put("frameJson", frame.toString()).put("paramsJson", params.toString()),
        )
    }

    private fun projectTabsLocked(bot: BotRecord?): JSONObject {
        val arr = JSONArray(); val seen = LinkedHashSet<String>()
        bot?.sessionThreadId?.takeIf { it.isNotBlank() }?.let { p ->
            seen.add(p); arr.put(JSONObject().put("tabId", p).put("title", "Chat 1").put("threadId", p).put("isPrimary", true))
        }
        bot?.chatTabs.orEmpty().forEachIndexed { i, tab ->
            val tid = tab.string("threadId").orEmpty()
            if (tab.string("closedAt") == null && tid.isNotBlank() && seen.add(tid)) {
                arr.put(JSONObject().put("tabId", tab.string("tabId") ?: tid).put("title", tab.string("title") ?: "Chat ${i + 2}").put("threadId", tid).put("isPrimary", false))
            }
        }
        val active = bot?.activeTabThreadId?.takeIf { it in seen } ?: seen.firstOrNull().orEmpty()
        return JSONObject().put("activeThreadId", active).put("tabs", arr)
    }

    private fun parseIsoMs(iso: String?): Long? = iso?.trim()?.takeIf { it.isNotEmpty() }?.let { runCatching { Instant.parse(it).toEpochMilli() }.getOrNull() }
}
