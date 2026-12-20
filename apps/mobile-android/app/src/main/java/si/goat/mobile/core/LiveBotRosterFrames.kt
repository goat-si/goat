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

internal typealias LiveBotChatTab = LiveBotChatTabRecord

internal data class ParsedBotModelSelection(
    val instanceId: String,
    val modelId: String,
    val reasoningEffort: String = "",
)

internal data class LiveBotProfile(
    val entry: BotRosterEntry,
    val session: String,
    val modelJson: String?,
    val chatTabs: List<LiveBotChatTabRecord> = emptyList(),
    val parsedModel: ParsedBotModelSelection? = null,
)

internal fun parseBotModelSelectionJson(raw: String?): ParsedBotModelSelection? {
    val obj = raw?.takeIf { it.isNotBlank() }?.let { runCatching { JSONObject(it) }.getOrNull() } ?: return null
    val instanceId = obj.string("instanceId") ?: return null
    val modelId = obj.string("model") ?: return null
    val options = obj.optJSONArray("options")
    val effortRaw = (0 until (options?.length() ?: 0)).firstNotNullOfOrNull { idx ->
        options?.optJSONObject(idx)?.takeIf { it.string("id") == "reasoningEffort" }?.string("value")
    }.orEmpty()
    val effort = effortRaw.trim().takeIf { it.isNotEmpty() }
        ?.replaceFirstChar { it.uppercaseChar() }
        .orEmpty()
    return ParsedBotModelSelection(instanceId = instanceId, modelId = modelId, reasoningEffort = effort)
}

internal fun parseLiveBotProfile(row: JSONObject): LiveBotProfile? {
    val id = row.string("botId") ?: return null
    val role = row.string("role") ?: return null
    if (role != "main" && role != "member") return null
    val face = row.optJSONObject("face")
    val model = row.optJSONObject("defaultModelSelection")?.takeIf {
        it.string("instanceId") != null && it.string("model") != null
    }
    val rawImageUrl = face?.string("imageUrl")?.trim()?.takeIf(avatarPath::matches)
    val rawImageCrop = face?.string("imageCrop")?.trim()?.takeIf { it in setOf("circle", "rounded", "square") }
    val rawAvatar = if (face?.optBoolean("goat") == true) "goat" else face?.string("shape")?.trim().orEmpty()
    val chatTabs = buildList {
        val arr = row.optJSONArray("chatTabs")
        if (arr != null) {
            for (i in 0 until arr.length()) {
                val tab = arr.optJSONObject(i) ?: continue
                val tid = tab.string("threadId") ?: continue
                val tabId = tab.string("tabId") ?: tab.string("id") ?: tid
                val title = tab.string("title") ?: "Chat ${i + 2}"
                add(LiveBotChatTabRecord(tabId = tabId, title = title, threadId = tid, closedAt = tab.string("closedAt")))
            }
        }
    }
    val modelStr = model?.toString()
    return LiveBotProfile(
        entry = BotRosterEntry(
            id = id,
            name = row.string("name") ?: return null,
            isMain = role == "main",
            purpose = row.string("purpose"),
            avatar = rawAvatar,
            avatarColor = face?.string("color")?.trim(),
            avatarImageUrl = rawImageUrl,
            avatarCrop = rawImageCrop,
        ),
        session = row.string("sessionThreadId") ?: return null,
        modelJson = modelStr,
        chatTabs = chatTabs,
        parsedModel = parseBotModelSelectionJson(modelStr),
    )
}

internal data class BotMachine(
    val socket: String,
    val label: String,
    val profiles: Map<String, LiveBotProfile> = emptyMap(),
    val operate: Boolean = false,
    val ready: Boolean = false,
    val error: String? = null,
    val subscription: String? = null,
    val models: Map<String, BotCreationModel> = emptyMap(),
    val didReset: Boolean = false,
)

/** A paired phone receives its local profiles on subscribe_cards, never local list_bots.
 * See packages/client-runtime/src/goat2/botMethods.ts:783-800. */
internal class LiveBotRosterFrames(private val workspace: MutableStateFlow<WorkspaceSnapshot>) {
    val machines = MutableStateFlow<Map<String, BotMachine>>(emptyMap())
    private val summariesByMachine = LinkedHashMap<String, List<BotSummary>>()

    @Synchronized
    fun connect(id: String, socket: String, label: String) {
        val old = machines.value[id]?.takeIf { it.socket == socket }
        if (old != null) {
            val next = old.copy(label = label, error = null)
            publish(id, next, workspaceChanged = next.ready && old.label != label)
        } else {
            publish(id, BotMachine(socket, label), workspaceChanged = id in summariesByMachine)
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
            workspaceChanged = true,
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
            workspaceChanged = machineId in summariesByMachine,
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
        var removedAnyPublished = false
        for (removedId in toRemove) {
            if (summariesByMachine.remove(removedId) != null) removedAnyPublished = true
        }
        if (removedAnyPublished) emitWorkspaceBots()
    }

    @Synchronized
    fun fail(id: String, socket: String) {
        val current = machines.value[id] ?: return
        if (socket == current.socket && !current.ready) {
            publish(id, current.failed(), workspaceChanged = id in summariesByMachine)
        }
    }

    private fun BotMachine.failed() = copy(profiles = emptyMap(), ready = false, error = "Could not sync bots. Try again.")

    @Synchronized
    fun accept(id: String, socket: String, frame: JSONObject) {
        val current = machines.value[id] ?: return
        if (current.socket != socket) return
        val type = frame.optString("type")
        if (type == "phone_hello") {
            // Host omits `scopes` on legacy pairings; absent scopes grant operate permission (S3-07).
            val hasExplicitScopes = frame.has("scopes") && !frame.isNull("scopes")
            val scopes = frame.optJSONArray("scopes")
            val operate = if (!hasExplicitScopes) {
                true
            } else {
                scopes != null && (0 until scopes.length()).any { scopes.optString(it) == "orchestration:operate" }
            }
            publish(id, current.copy(operate = operate), workspaceChanged = false)
            return
        }
        if (!frame.isNull("machine")) return
        if (type == "providers") {
            publish(id, current.copy(models = botModels(frame)), workspaceChanged = false)
            return
        }
        val sub = frame.string("subId") ?: return
        if (current.subscription != null && sub != current.subscription && type != "cards_reset") return
        val state = current.copy(subscription = sub)
        val next = when (type) {
            "cards_reset" -> state.copy(profiles = emptyMap(), ready = false, error = null, didReset = true)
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
        val affectsWorkspace = next.ready || current.ready || id in summariesByMachine
        publish(id, next, workspaceChanged = affectsWorkspace)
    }

    private fun publish(id: String, next: BotMachine?, workspaceChanged: Boolean) {
        val all = if (next == null) machines.value - id else machines.value + (id to next)
        machines.value = all
        if (!workspaceChanged) return
        if (next != null && next.ready) {
            summariesByMachine[id] = buildMachineSummaries(id, next)
        } else {
            summariesByMachine.remove(id)
        }
        emitWorkspaceBots()
    }

    private fun buildMachineSummaries(envId: String, machine: BotMachine): List<BotSummary> =
        machine.profiles.values
            .sortedWith(compareByDescending<LiveBotProfile> { it.entry.isMain }.thenBy { it.entry.name.lowercase() })
            .map { profile ->
                val bot = profile.entry
                val parsedModel = profile.parsedModel ?: parseBotModelSelectionJson(profile.modelJson)
                BotSummary(
                    id = bot.id,
                    name = bot.name,
                    environmentName = machine.label,
                    status = BotRunStatus.ONLINE,
                    statusDetail = bot.purpose.orEmpty(),
                    activeThreadCount = 0,
                    roleSummary = bot.purpose.orEmpty(),
                    defaultModelLabel = parsedModel?.modelId.orEmpty(),
                    rosterEnvironmentId = envId,
                    sessionThreadId = profile.session,
                    isMain = bot.isMain,
                    avatar = bot.avatar,
                    avatarColor = bot.avatarColor,
                    avatarImageUrl = bot.avatarImageUrl,
                    avatarCrop = bot.avatarCrop,
                    defaultModelId = parsedModel?.modelId,
                    defaultProviderInstanceId = parsedModel?.instanceId,
                    defaultReasoningEffort = parsedModel?.reasoningEffort.orEmpty(),
                )
            }

    private fun emitWorkspaceBots() {
        var total = 0
        for (list in summariesByMachine.values) total += list.size
        val summaries = ArrayList<BotSummary>(total)
        for (list in summariesByMachine.values) summaries.addAll(list)
        workspace.update { prev ->
            if (prev.bots == summaries) prev else prev.copy(bots = summaries)
        }
    }

    internal fun parseProfile(row: JSONObject, id: String): LiveBotProfile? =
        parseLiveBotProfile(row)?.takeIf { it.entry.id == id }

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
internal val avatarPath = Regex("/api/bots/avatars/av_[0-9a-f]{32}\\.(png|jpe?g|webp|gif)")
