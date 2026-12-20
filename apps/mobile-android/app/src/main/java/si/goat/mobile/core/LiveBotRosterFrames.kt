package si.goat.mobile.core

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import org.json.JSONObject

internal data class LiveBotChatTabRecord(
    val tabId: String,
    val title: String,
    val threadId: String,
    val closedAt: String? = null,
)

internal data class LiveBotProfile(
    val entry: BotRosterEntry,
    val session: String,
    val modelJson: String?,
    val chatTabs: List<LiveBotChatTabRecord> = emptyList(),
)

internal data class BotMachine(
    val socket: String,
    val label: String,
    val profiles: Map<String, LiveBotProfile> = emptyMap(),
    val operate: Boolean = false,
    val ready: Boolean = false,
    val error: String? = null,
    val subscription: String? = null,
    val models: Map<String, BotCreationModel> = emptyMap(),
)

/** A paired phone receives its local profiles on subscribe_cards, never local list_bots.
 * See packages/client-runtime/src/goat2/botMethods.ts:783-800. */
internal class LiveBotRosterFrames(private val workspace: MutableStateFlow<WorkspaceSnapshot>) {
    val machines = MutableStateFlow<Map<String, BotMachine>>(emptyMap())

    @Synchronized
    fun connect(id: String, socket: String, label: String) {
        val old = machines.value[id]?.takeIf { it.socket == socket }
        if (old != null) {
            publish(id, old.copy(label = label, error = null))
        } else {
            publish(id, BotMachine(socket, label))
        }
    }

    @Synchronized
    fun publishRemoteBots(machineId: String, hubSocket: String, label: String, bots: List<LiveBotProfile>) {
        val profiles = LinkedHashMap<String, LiveBotProfile>(bots.size)
        for (bot in bots) profiles[bot.entry.id] = bot
        publish(
            machineId,
            BotMachine(
                socket = hubSocket,
                label = label,
                profiles = profiles,
                operate = false,
                ready = true,
                error = null,
            ),
        )
    }

    @Synchronized
    fun failRemoteBots(machineId: String, hubSocket: String, label: String, message: String) {
        publish(
            machineId,
            BotMachine(
                socket = hubSocket,
                label = label,
                profiles = emptyMap(),
                operate = false,
                ready = false,
                error = message,
            ),
        )
    }

    @Synchronized
    fun disconnect(id: String, socket: String? = null) {
        val current = machines.value
        val previous = current[id]
        val closedSocket = socket ?: previous?.socket
        val toRemove = buildSet {
            if (previous != null && (socket == null || socket == previous.socket)) add(id)
            if (closedSocket != null) {
                for ((envId, machine) in current) {
                    if (machine.socket == closedSocket) add(envId)
                }
            }
        }
        if (toRemove.isEmpty()) return
        val remaining = current - toRemove
        machines.value = remaining
        publishWorkspaceBots(remaining)
    }

    @Synchronized
    fun fail(id: String, socket: String) {
        val current = machines.value[id] ?: return
        if (socket == current.socket && !current.ready) publish(id, current.failed())
    }

    private fun BotMachine.failed() = copy(profiles = emptyMap(), ready = false, error = "Could not sync bots. Try again.")

    @Synchronized
    fun accept(id: String, socket: String, frame: JSONObject) {
        val current = machines.value[id] ?: return
        if (current.socket != socket) return
        val type = frame.optString("type")
        if (type == "phone_hello") {
            val scopes = frame.optJSONArray("scopes")
            val operate = scopes != null && (0 until scopes.length()).any { scopes.optString(it) == "orchestration:operate" }
            publish(id, current.copy(operate = operate))
            return
        }
        if (!frame.isNull("machine")) return
        if (type == "providers") {
            publish(id, current.copy(models = botModels(frame)))
            return
        }
        val sub = frame.string("subId") ?: return
        if (current.subscription != null && sub != current.subscription) return
        val state = current.copy(subscription = sub)
        val next = when (type) {
            "cards_reset" -> state.copy(profiles = emptyMap(), ready = false, error = null)
            "bot_changed" -> {
                val row = frame.optJSONObject("bot")
                val key = row?.string("botId")
                if (key == null) state.failed()
                else if (row.string("archivedAt") != null) state.copy(profiles = state.profiles - key)
                else parseProfile(row, key)?.let { state.copy(profiles = state.profiles + (key to it)) } ?: state.failed()
            }
            "bot_removed" -> frame.string("botId")?.let { state.copy(profiles = state.profiles - it) } ?: state.failed()
            "cards_caught_up" -> state.copy(ready = state.error == null)
            "error" -> if (current.subscription == sub) state.failed() else return
            else -> return
        }
        publish(id, next)
    }

    private fun publish(id: String, next: BotMachine?) {
        val all = if (next == null) machines.value - id else machines.value + (id to next)
        machines.value = all
        publishWorkspaceBots(all)
    }

    private fun publishWorkspaceBots(all: Map<String, BotMachine>) {
        val summaries = all.entries.filter { it.value.ready }.flatMap { (envId, machine) ->
            machine.profiles.values.map { profile ->
                val bot = profile.entry
                BotSummary(
                    id = bot.id,
                    name = bot.name,
                    environmentName = machine.label,
                    status = BotRunStatus.ONLINE,
                    statusDetail = bot.purpose.orEmpty(),
                    activeThreadCount = 0,
                    roleSummary = bot.purpose.orEmpty(),
                    defaultModelLabel = profile.modelJson?.let { JSONObject(it).optString("model") }.orEmpty(),
                    rosterEnvironmentId = envId,
                    sessionThreadId = profile.session,
                )
            }
        }
        workspace.update { it.copy(bots = summaries) }
    }

    internal fun parseProfile(row: JSONObject, id: String): LiveBotProfile? {
        val role = row.string("role")?.lowercase() ?: return null
        if (role != "main" && role != "member") return null
        val face = row.optJSONObject("face")
        val model = row.optJSONObject("defaultModelSelection")?.takeIf {
            it.string("instanceId") != null && it.string("model") != null
        }
        val tabsArr = row.optJSONArray("chatTabs")
        val tabs = if (tabsArr == null) emptyList() else buildList(tabsArr.length()) {
            for (i in 0 until tabsArr.length()) {
                val t = tabsArr.optJSONObject(i) ?: continue
                val threadId = t.string("threadId") ?: continue
                val tabId = t.string("tabId") ?: t.string("id") ?: threadId
                val title = t.string("title") ?: "Chat ${i + 2}"
                add(LiveBotChatTabRecord(tabId = tabId, title = title, threadId = threadId, closedAt = t.string("closedAt")))
            }
        }
        return LiveBotProfile(
            BotRosterEntry(
                id, row.string("name") ?: return null, role == "main", row.string("purpose"),
                if (face?.optBoolean("goat") == true) "goat" else face?.string("shape").orEmpty(),
                face?.string("color"), face?.string("imageUrl")?.takeIf(avatarPath::matches), face?.string("imageCrop"),
            ),
            row.string("sessionThreadId") ?: return null,
            model?.toString(),
            chatTabs = tabs,
        )
    }

    // The choice ID encodes the exact pair, including when two providers advertise the same slug.
    private fun botModels(frame: JSONObject): Map<String, BotCreationModel> = buildMap {
        val providers = frame.optJSONArray("providers") ?: return@buildMap
        for (i in 0 until providers.length()) {
            val provider = providers.optJSONObject(i) ?: continue
            if (!provider.optBoolean("enabled", true)) continue
            val instance = provider.string("instanceId") ?: continue
            val models = provider.optJSONObject("probe")?.optJSONArray("models") ?: provider.optJSONArray("models") ?: continue
            for (j in 0 until models.length()) {
                val model = models.optJSONObject(j) ?: continue
                val slug = model.string("slug") ?: model.string("id") ?: continue
                val key = JSONObject().put("instanceId", instance).put("model", slug).toString()
                val name = model.string("name") ?: model.string("displayName") ?: slug
                put(key, BotCreationModel(key, "$name · $instance"))
            }
        }
    }
}

internal fun JSONObject.string(key: String) = (opt(key) as? String)?.takeIf { it.isNotBlank() }
internal val avatarPath = Regex("/api/bots/avatars/av_[0-9a-f]{32}\\.(png|jpg|webp|gif)")
