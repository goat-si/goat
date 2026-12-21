package si.goat.mobile.features.bots

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import org.json.JSONObject
import si.goat.mobile.core.models.BotRunStatus
import si.goat.mobile.core.models.BotSummary
import si.goat.mobile.core.ffi.DirectCoreUtilityUniFfi
import si.goat.mobile.core.ffi.UniFFINativeClientBridge
import si.goat.mobile.core.ffi.UniFFIReflectionSupport
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.HostStatusRecord
import si.goat.mobile.core.rpc.PoolOwnerRecord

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
    val rawImageUrl = face?.string("imageUrl")?.let(::validateBotAvatarPath)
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
    val resetAfterReady: Boolean = false,
)

/** A paired phone receives its local profiles on subscribe_cards, never local list_bots.
 * See packages/client-runtime/src/goat2/botMethods.ts:783-800. */
internal class LiveBotRosterFrames(private val workspace: MutableStateFlow<WorkspaceSnapshot>) {
    val machines = MutableStateFlow<Map<String, BotMachine>>(emptyMap())
    private val _syncVersion = MutableStateFlow(0L)
    val syncVersion: StateFlow<Long> = _syncVersion.asStateFlow()
    private val summariesByMachine = LinkedHashMap<String, List<BotSummary>>()
    private val poolOwnerByEnv = LinkedHashMap<String, PoolOwnerRecord>()
    private val localNodeIdsByEnv = LinkedHashMap<String, Set<String>>()
    private val remoteHubSyncing = LinkedHashSet<String>()
    private val ignoredSubIds = java.util.concurrent.ConcurrentHashMap.newKeySet<String>()

    /** Marks one-shot pagination `subId`s (including opaque Rust FFI `sub-{seq}` IDs) so they never hijack bot roster tracking. */
    fun markIgnoredSubscriptionId(subId: String) {
        if (subId.isNotBlank()) ignoredSubIds.add(subId)
    }

    @Synchronized
    fun isPoolSecondary(envId: String): Boolean {
        val owner = poolOwnerByEnv[envId] ?: return false
        if (owner.nodeId == envId) return false
        return owner.nodeId !in localNodeIdsByEnv[envId].orEmpty()
    }

    @Synchronized
    fun poolOwnerFor(envId: String): PoolOwnerRecord? = poolOwnerByEnv[envId]

    @Synchronized
    fun onHostStatus(envId: String, status: HostStatusRecord, localNodeIds: Set<String>) {
        if (envId.isBlank()) return
        val previousOwner = poolOwnerByEnv[envId]
        localNodeIdsByEnv[envId] = localNodeIds + envId
        val owner = status.poolOwner
        if (owner == null) poolOwnerByEnv.remove(envId) else poolOwnerByEnv[envId] = owner
        var workspaceDirty = false
        if (previousOwner != null && previousOwner.nodeId != owner?.nodeId) {
            val envSocket = machines.value[envId]?.socket
            val prevHubMachine = machines.value[previousOwner.nodeId]
            if (envSocket != null && prevHubMachine?.socket == envSocket) {
                remoteHubSyncing.remove(previousOwner.nodeId)
                machines.value = machines.value - previousOwner.nodeId
                if (summariesByMachine.remove(previousOwner.nodeId) != null) workspaceDirty = true
            }
        }
        if (isPoolSecondary(envId)) {
            if (summariesByMachine.remove(envId) != null) workspaceDirty = true
        } else {
            val machine = machines.value[envId]
            val hasPublishable = machine != null && (machine.ready || (machine.profiles.isNotEmpty() && machine.error == null && !machine.resetAfterReady))
            if (hasPublishable) {
                summariesByMachine[envId] = buildMachineSummaries(envId, machine!!)
                workspaceDirty = true
            }
        }
        if (workspaceDirty) emitWorkspaceBots()
        _syncVersion.value += 1L
    }

    @Synchronized
    fun clearHostPoolState(envId: String) {
        val removed = poolOwnerByEnv.remove(envId) != null || localNodeIdsByEnv.remove(envId) != null
        if (removed) _syncVersion.value += 1L
    }

    @Synchronized
    fun markRemoteHubSyncing(machineId: String, syncing: Boolean) {
        val clean = machineId.trim()
        if (clean.isEmpty()) return
        val changed = if (syncing) remoteHubSyncing.add(clean) else remoteHubSyncing.remove(clean)
        if (changed) _syncVersion.value += 1L
    }

    @Synchronized
    fun isRemoteHubSyncing(machineId: String): Boolean = machineId.trim() in remoteHubSyncing

    @Synchronized
    fun isBotsSyncing(scopeEnvironmentId: String? = null): Boolean {
        val scope = scopeEnvironmentId?.trim()?.takeIf { it.isNotEmpty() }
        if (scope != null) {
            if (scope in remoteHubSyncing) return true
            if (isPoolSecondary(scope)) {
                val owner = poolOwnerByEnv[scope]
                if (owner != null && owner.isReady) {
                    val directHubEnv = localNodeIdsByEnv.entries.firstOrNull { (id, ids) ->
                        id != scope && owner.nodeId in ids
                    }?.key
                    val hubMachine = machines.value[directHubEnv ?: owner.nodeId]
                    if (owner.nodeId in remoteHubSyncing || (hubMachine == null || (!hubMachine.ready && hubMachine.error == null))) {
                        return true
                    }
                }
                return false
            }
            val machine = machines.value[scope] ?: return false
            return !machine.ready && machine.error == null && machine.profiles.isEmpty()
        }
        if (remoteHubSyncing.isNotEmpty()) return true
        val nonSecondary = machines.value.filterKeys { !isPoolSecondary(it) }
        if (nonSecondary.isEmpty()) return false
        if (nonSecondary.values.any { it.error == null && !it.resetAfterReady && (it.ready || it.profiles.isNotEmpty()) }) {
            return false
        }
        return nonSecondary.values.any { !it.ready && it.error == null }
    }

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

    /**
     * Resets the bound `subscribe_cards` subscription id and error state for an in-place retry on
     * an already-connected socket so the refreshed `bot_changed` / `cards_caught_up` frames arriving
     * under the new `subId` are accepted even when `after` cursor skips `cards_reset`.
     */
    @Synchronized
    fun prepareInPlaceRefresh(id: String, socket: String) {
        val old = machines.value[id]?.takeIf { it.socket == socket } ?: return
        publish(
            id,
            old.copy(subscription = null, error = null, ready = false, resetAfterReady = false),
            workspaceChanged = false,
        )
    }

    @Synchronized
    fun publishRemoteBots(machineId: String, hubSocket: String, label: String, bots: List<LiveBotProfile>) {
        remoteHubSyncing.remove(machineId)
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
        _syncVersion.value += 1L
    }

    @Synchronized
    fun failRemoteBots(machineId: String, hubSocket: String, label: String, message: String) {
        remoteHubSyncing.remove(machineId)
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
        _syncVersion.value += 1L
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
        // P1-2: Never wipe already-arrived live bots when 1 slow peer delays cards_caught_up past 45s.
        if (socket == current.socket && !current.ready && (current.profiles.isEmpty() || current.resetAfterReady)) {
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
        // Ignore one-shot card pagination subIds (explicitly recorded opaque Rust FFI subIds + legacy prefixes).
        if (sub in ignoredSubIds ||
            sub.startsWith("sub-ws:cards:list:") || sub.startsWith("sub-ws:cards:page:") ||
            sub.startsWith("ws:cards:list:") || sub.startsWith("ws:cards:page:")
        ) {
            return
        }
        if (current.subscription != null && sub != current.subscription && type != "cards_reset") return
        val state = current.copy(subscription = sub)
        val next = when (type) {
            "cards_reset" -> state.copy(
                profiles = emptyMap(),
                ready = false,
                error = null,
                didReset = true,
                resetAfterReady = current.ready || current.resetAfterReady,
            )
            "bot_changed" -> {
                val row = frame.optJSONObject("bot")
                val key = row?.string("botId")
                if (key == null) state.failed()
                else if (row.string("archivedAt") != null) state.copy(profiles = state.profiles - key)
                else parseProfile(row, key)?.let { state.copy(profiles = state.profiles + (key to it)) } ?: state.failed()
            }
            "bot_removed" -> frame.string("botId")?.let { state.copy(profiles = state.profiles - it) } ?: state.failed()
            "cards_caught_up" -> state.copy(ready = state.error == null, resetAfterReady = false)
            "error" -> if (current.subscription == sub) state.failed() else return
            else -> return
        }
        val hasPublishableBots = next.ready || (next.profiles.isNotEmpty() && next.error == null && !next.resetAfterReady)
        val affectsWorkspace = hasPublishableBots || current.ready || id in summariesByMachine
        publish(id, next, workspaceChanged = affectsWorkspace)
    }

    private fun publish(id: String, next: BotMachine?, workspaceChanged: Boolean) {
        val all = if (next == null) machines.value - id else machines.value + (id to next)
        machines.value = all
        if (!workspaceChanged) return
        val hasPublishableBots = next != null && !isPoolSecondary(id) &&
            (next.ready || (next.profiles.isNotEmpty() && next.error == null && !next.resetAfterReady))
        if (hasPublishableBots) {
            summariesByMachine[id] = buildMachineSummaries(id, next!!)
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
        val deduped = LinkedHashMap<Pair<String, String>, BotSummary>()
        for ((envId, list) in summariesByMachine) {
            if (isPoolSecondary(envId)) continue
            for (bot in list) {
                val scopedKey = (bot.rosterEnvironmentId?.takeIf { it.isNotBlank() } ?: envId) to bot.id
                deduped[scopedKey] = bot
            }
        }
        val summaries = deduped.values.toList()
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

/**
 * Single canonical bridge to Rust `mobile_ui_contracts_ffi` (`LANE-RS-8`:
 * `validate_bot_avatar_path`, `is_valid_bot_avatar_path`).
 *
 * Routes production Android calls through UniFFI `expo.modules.goatpenrs.core.Goat_client_coreKt`
 * and uses an exact zero-regex pure-JVM port ONLY when the native `.so` / bindings are absent
 * (Robolectric/JVM unit tests). When Rust is loaded and rejects a path with `FfiBotAvatarPathError`,
 * the rejection is authoritative and NEVER falls back to Kotlin.
 */
internal object BotAvatarPathContract {
    private const val TOP_LEVEL_CLASS: String = "${UniFFINativeClientBridge.PKG}.Goat_client_coreKt"
    private const val MAX_BOT_AVATAR_PATH_BYTES: Int = 2048
    private val ALLOWED_PREFIXES = arrayOf("/api/bots/avatars/", "/api/media-gen/file/")
    private val ALLOWED_EXTENSIONS = arrayOf("png", "jpg", "jpeg", "webp", "gif")

    @Volatile
    private var validateOverride: ((String) -> String?)? = null

    @Volatile
    private var isValidOverride: ((String) -> Boolean)? = null

    internal fun setRuntimeOverrideForTests(
        validate: ((String) -> String?)?,
        isValid: ((String) -> Boolean)?,
    ) {
        validateOverride = validate
        isValidOverride = isValid
    }

    internal fun resetForTests() {
        validateOverride = null
        isValidOverride = null
    }

    fun validate(path: String): String? {
        validateOverride?.let { return it(path) }
        when (val direct = DirectCoreUtilityUniFfi.validateBotAvatarPath(path)) {
            is DirectCoreUtilityUniFfi.AvatarPathResult.Valid -> return direct.canonicalPath
            DirectCoreUtilityUniFfi.AvatarPathResult.Rejected -> return null
            null -> Unit
        }
        if (UniFFINativeClientBridge.isAvailable()) {
            val topLevel = UniFFIReflectionSupport.loadClassOrNull(TOP_LEVEL_CLASS)
            if (topLevel != null && UniFFIReflectionSupport.findMethod(topLevel, "validateBotAvatarPath", 1) != null) {
                return try {
                    UniFFIReflectionSupport.invokeStatic(topLevel, "validateBotAvatarPath", path)?.toString()
                } catch (_: LinkageError) {
                    validateFallback(path)
                } catch (_: ClassNotFoundException) {
                    validateFallback(path)
                } catch (_: NoSuchMethodException) {
                    validateFallback(path)
                } catch (_: Throwable) {
                    // Authoritative Rust FfiBotAvatarPathError rejection: never fall back.
                    null
                }
            }
        }
        return validateFallback(path)
    }

    fun isValid(path: String): Boolean {
        isValidOverride?.let { return it(path) }
        DirectCoreUtilityUniFfi.isValidBotAvatarPath(path)?.let { return it }
        if (UniFFINativeClientBridge.isAvailable()) {
            val topLevel = UniFFIReflectionSupport.loadClassOrNull(TOP_LEVEL_CLASS)
            if (topLevel != null && UniFFIReflectionSupport.findMethod(topLevel, "isValidBotAvatarPath", 1) != null) {
                return try {
                    UniFFIReflectionSupport.invokeStatic(topLevel, "isValidBotAvatarPath", path) as? Boolean ?: false
                } catch (_: LinkageError) {
                    validateFallback(path) != null
                } catch (_: ClassNotFoundException) {
                    validateFallback(path) != null
                } catch (_: NoSuchMethodException) {
                    validateFallback(path) != null
                } catch (_: Throwable) {
                    false
                }
            }
        }
        return validateFallback(path) != null
    }

    private fun validateFallback(path: String): String? {
        if (path.length > MAX_BOT_AVATAR_PATH_BYTES) return null
        for (i in path.indices) {
            val code = path[i].code
            if (code < 0x20 || code >= 0x7F) return null
        }
        val trimmed = path.trim { it == ' ' }
        if (trimmed.isEmpty()) return null
        for (i in trimmed.indices) {
            if (trimmed[i].code <= 0x20) return null
        }
        if (trimmed.contains('\\') ||
            trimmed.contains("..") ||
            trimmed.contains("://") ||
            trimmed.contains('#') ||
            trimmed.contains("//")
        ) {
            return null
        }
        val qIdx = trimmed.indexOf('?')
        val pathPart = if (qIdx >= 0) trimmed.substring(0, qIdx) else trimmed
        val queryPart = if (qIdx >= 0) trimmed.substring(qIdx + 1) else null

        val prefix = ALLOWED_PREFIXES.firstOrNull { pathPart.startsWith(it) } ?: return null
        val remainder = pathPart.substring(prefix.length)
        if (remainder.isEmpty() || remainder.startsWith('/') || remainder.endsWith('/')) return null

        var lastSegment = ""
        for (segment in remainder.split('/')) {
            if (segment.isEmpty() || segment.startsWith('.') || segment.endsWith('.')) return null
            for (ch in segment) {
                val ok = (ch in 'a'..'z') || (ch in 'A'..'Z') || (ch in '0'..'9') || ch == '.' || ch == '_' || ch == '-'
                if (!ok) return null
            }
            lastSegment = segment
        }
        val dotIdx = lastSegment.lastIndexOf('.')
        if (dotIdx <= 0 || dotIdx == lastSegment.lastIndex) return null
        val stem = lastSegment.substring(0, dotIdx)
        val ext = lastSegment.substring(dotIdx + 1)
        if (stem.startsWith('.') || stem.endsWith('.')) return null
        if (ALLOWED_EXTENSIONS.none { it.equals(ext, ignoreCase = true) }) return null

        if (queryPart != null && !isValidAvatarQuery(queryPart)) return null
        return trimmed
    }

    private fun isValidAvatarQuery(query: String): Boolean {
        if (query.isEmpty() || query.contains('?')) return false
        for (pair in query.split('&')) {
            if (pair.isEmpty()) return false
            val eqIdx = pair.indexOf('=')
            val key = if (eqIdx >= 0) pair.substring(0, eqIdx) else pair
            if (key.isEmpty()) return false
            var i = 0
            while (i < pair.length) {
                val ch = pair[i]
                if (ch == '%') {
                    if (i + 2 >= pair.length) return false
                    val h1 = hexNibble(pair[i + 1])
                    val h2 = hexNibble(pair[i + 2])
                    if (h1 < 0 || h2 < 0) return false
                    val decoded = (h1 shl 4) or h2
                    if (decoded <= 0x20 ||
                        decoded >= 0x7F ||
                        decoded == '.'.code ||
                        decoded == '/'.code ||
                        decoded == '\\'.code ||
                        decoded == '#'.code ||
                        decoded == '%'.code ||
                        decoded == '?'.code
                    ) {
                        return false
                    }
                    i += 3
                    continue
                }
                val ok = (ch in 'a'..'z') || (ch in 'A'..'Z') || (ch in '0'..'9') ||
                    ch == '.' || ch == '_' || ch == '-' || ch == '~' || ch == '='
                if (!ok) return false
                i++
            }
        }
        return true
    }

    private fun hexNibble(ch: Char): Int = when (ch) {
        in '0'..'9' -> ch - '0'
        in 'a'..'f' -> ch - 'a' + 10
        in 'A'..'F' -> ch - 'A' + 10
        else -> -1
    }
}

internal fun validateBotAvatarPath(path: String): String? = BotAvatarPathContract.validate(path)

internal fun isValidBotAvatarPath(path: String): Boolean = BotAvatarPathContract.isValid(path)

/** Compatibility facade for sibling callers; delegates strictly to Rust [isValidBotAvatarPath]. */
internal object avatarPath {
    fun matches(input: CharSequence): Boolean = isValidBotAvatarPath(input.toString())
}

/** Mirror of Rust `FfiDerivedBotFace` (`LANE-RS-8`: `derive_bot_face`). */
internal data class RustDerivedBotFace(
    val shape: String,
    val shapeIndex: Int,
    val paletteId: String,
    val paletteIndex: Int,
    val accentHex: String,
    val accentForegroundHex: String,
    val isGoat: Boolean,
)

/**
 * Canonical bridge to Rust `mobile_ui_contracts_ffi::derive_bot_face` (`LANE-RS-8`).
 * Routes production Android calls through UniFFI `Goat_client_coreKt.deriveBotFace` and
 * falls back to an exact FNV-1a UTF-16 port only when native `.so` is absent in pure JVM tests.
 */
internal object BotFaceContractBridge {
    private const val TOP_LEVEL_CLASS: String = "${UniFFINativeClientBridge.PKG}.Goat_client_coreKt"

    private val SHAPES = arrayOf(
        "round", "squircle", "bean", "pebble", "hex", "tri", "cloud", "flower",
        "drop", "diamond", "shield", "tall", "cat", "star", "clover", "ghost",
    )

    private val COLORS = arrayOf(
        "zinc" to "#18181B",
        "slate" to "#5F6672",
        "stone" to "#8C8279",
        "clay" to "#B4644A",
        "ember" to "#E9782F",
        "wheat" to "#D6A23F",
        "moss" to "#5C9A57",
        "glacier" to "#3E9DA0",
        "goat" to "#1B4ED8",
        "dusk" to "#7259D6",
        "heather" to "#BE5A97",
    )

    @Volatile
    private var runtimeOverride: ((String) -> RustDerivedBotFace)? = null

    internal fun setRuntimeOverrideForTests(override: ((String) -> RustDerivedBotFace)?) {
        runtimeOverride = override
    }

    internal fun resetForTests() {
        runtimeOverride = null
    }

    fun deriveBotFace(botId: String): RustDerivedBotFace {
        runtimeOverride?.let { return it(botId) }
        if (UniFFINativeClientBridge.isAvailable()) {
            val topLevel = UniFFIReflectionSupport.loadClassOrNull(TOP_LEVEL_CLASS)
            if (topLevel != null && UniFFIReflectionSupport.findMethod(topLevel, "deriveBotFace", 1) != null) {
                val raw = runCatching {
                    UniFFIReflectionSupport.invokeStatic(topLevel, "deriveBotFace", botId)
                }.getOrNull()
                if (raw != null) {
                    val shape = UniFFIReflectionSupport.readString(raw, "shape")
                    val accentHex = UniFFIReflectionSupport.readString(raw, "accentHex")
                    if (shape.isNotEmpty() && accentHex.isNotEmpty()) {
                        return RustDerivedBotFace(
                            shape = shape,
                            shapeIndex = UniFFIReflectionSupport.readInt(raw, "shapeIndex"),
                            paletteId = UniFFIReflectionSupport.readString(raw, "paletteId"),
                            paletteIndex = UniFFIReflectionSupport.readInt(raw, "paletteIndex"),
                            accentHex = accentHex,
                            accentForegroundHex = UniFFIReflectionSupport.readString(raw, "accentForegroundHex", "#FFFFFF"),
                            isGoat = UniFFIReflectionSupport.readBoolean(raw, "isGoat", false),
                        )
                    }
                }
            }
        }
        return deriveBotFaceFallback(botId)
    }

    internal fun isExplicitHexColor(raw: String?): String? {
        val trimmed = raw?.trim().orEmpty()
        if (trimmed.length != 7 || trimmed[0] != '#') return null
        for (i in 1..6) {
            val c = trimmed[i]
            val hex = (c in '0'..'9') || (c in 'a'..'f') || (c in 'A'..'F')
            if (!hex) return null
        }
        return trimmed
    }

    private fun deriveBotFaceFallback(botId: String): RustDerivedBotFace {
        var hash: UInt = 2_166_136_261u
        for (i in botId.indices) {
            hash = (hash xor botId[i].code.toUInt()) * 16_777_619u
        }
        val shapeCount = SHAPES.size.toUInt()
        val colorCount = COLORS.size.toUInt()
        val shapeIndex = (hash % shapeCount).toInt()
        val paletteIndex = ((hash / shapeCount) % colorCount).toInt()
        val shape = SHAPES.getOrElse(shapeIndex) { "squircle" }
        val (paletteId, accentHex) = COLORS.getOrElse(paletteIndex) { "zinc" to "#18181B" }
        val lum = relativeLuminanceHex(accentHex)
        val contrastBlack = (lum + 0.05) / 0.05
        val contrastWhite = 1.05 / (lum + 0.05)
        val fgHex = if (contrastBlack >= contrastWhite) "#000000" else "#FFFFFF"
        return RustDerivedBotFace(
            shape = shape,
            shapeIndex = shapeIndex,
            paletteId = paletteId,
            paletteIndex = paletteIndex,
            accentHex = accentHex,
            accentForegroundHex = fgHex,
            isGoat = false,
        )
    }

    private fun relativeLuminanceHex(hex: String): Double {
        val rgb = hex.removePrefix("#").toIntOrNull(16) ?: return 0.0
        fun lin(c: Int): Double {
            val s = c / 255.0
            return if (s <= 0.04045) s / 12.92 else Math.pow((s + 0.055) / 1.055, 2.4)
        }
        return 0.2126 * lin((rgb ushr 16) and 0xFF) +
            0.7152 * lin((rgb ushr 8) and 0xFF) +
            0.0722 * lin(rgb and 0xFF)
    }
}
