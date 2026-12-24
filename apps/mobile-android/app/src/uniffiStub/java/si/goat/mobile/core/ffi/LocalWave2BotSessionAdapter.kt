package si.goat.mobile.core.ffi

import java.time.Instant
import java.util.Locale
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.features.bots.FfiBotSessionEnvelope
import si.goat.mobile.features.bots.RustWave2BotSessionAdapter
import si.goat.mobile.features.bots.string

/** Stands in for the bot session store of the Rust library on a JVM without it. An app never contains it. */
internal class LocalWave2BotSessionAdapter : RustWave2BotSessionAdapter {
    private data class HostState(val environmentId: String, val machineLabel: String, val isOnline: Boolean, val canOperate: Boolean, val canManageRoutines: Boolean, var rosterReady: Boolean = false)
    private data class BotRecord(val id: String, val environmentId: String, val name: String, val isMain: Boolean, val sessionThreadId: String?, val chatTabs: MutableList<JSONObject> = mutableListOf(), var activeTabThreadId: String? = null)

    private val lock = Any()
    private val roster = BotRosterStandIn()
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
            roster.ingest(type, frame)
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

    override fun projectRosterView(requestJson: String, nowMs: Long) = synchronized(lock) { env(roster.view(JSONObject(requestJson).also(::checkVersion))) }

    override fun changeRosterPin(requestJson: String, key: String, pinned: Boolean, nowMs: Long) =
        synchronized(lock) { env(roster.changePin(JSONObject(requestJson).also(::checkVersion), key, pinned)) }

    override fun listBotRooms(requestJson: String, nowMs: Long): FfiBotSessionEnvelope = throw UnsupportedOperationException("Shared rooms need the Rust library.")

    override fun close() = Unit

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
