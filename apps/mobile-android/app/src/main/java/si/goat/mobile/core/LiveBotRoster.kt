package si.goat.mobile.core

import kotlinx.coroutines.ExperimentalForInheritanceCoroutinesApi
import kotlinx.coroutines.flow.FlowCollector
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.launch
import org.json.JSONObject
import java.util.UUID
import java.util.concurrent.atomic.AtomicInteger

internal class LiveBotRoster(
    private val runtime: LiveGoatCoreClientRuntime,
    private val workspace: StateFlow<WorkspaceSnapshot>,
    private val paired: (String) -> Boolean,
    private val reconnect: suspend (String) -> CoreActionResult,
    private val http: LivePenHttp,
    private val avatarCache: LiveBotAvatarCache = LiveBotAvatarCache(),
) : GoatBotRosterClient {
    private val selected = MutableStateFlow<String?>(null)
    private val machines = runtime.frames.botRoster.machines
    private val activeCollectors = AtomicInteger(0)
    private val sharedRoster: StateFlow<BotRosterSnapshot> = combine(selected, workspace, machines, ::snapshot)
        .stateIn(runtime.scope, SharingStarted.WhileSubscribed(5_000L), BotRosterSnapshot())
    @OptIn(ExperimentalForInheritanceCoroutinesApi::class)
    override val botRoster: StateFlow<BotRosterSnapshot> = object : StateFlow<BotRosterSnapshot> {
        override val replayCache: List<BotRosterSnapshot>
            get() = if (activeCollectors.get() > 0) sharedRoster.replayCache else listOf(value)
        override val value: BotRosterSnapshot
            get() = if (activeCollectors.get() > 0) sharedRoster.value else snapshot(selected.value, workspace.value, machines.value)

        override suspend fun collect(collector: FlowCollector<BotRosterSnapshot>): Nothing {
            activeCollectors.incrementAndGet()
            try {
                sharedRoster.collect(collector)
            } finally {
                activeCollectors.decrementAndGet()
            }
        }
    }

    private fun snapshot(id: String?, ws: WorkspaceSnapshot, states: Map<String, BotMachine>): BotRosterSnapshot {
        val host = if (id != null) ws.hosts.find { it.id == id }
            else ws.hosts.find { it.isActive } ?: ws.hosts.singleOrNull()
        if (host == null) return BotRosterSnapshot(catalogLoading = ws.isLoading)
        val state = states[host.id]
        val base = BotRosterSnapshot(environmentId = host.id, computerLabel = host.name, canRetry = paired(host.id))
        if (host.authExpired) return base.copy(phase = BotRosterPhase.REFUSED, refusedBy = host.name, canRetry = false)
        if (!host.isOnline || state == null) {
            val connecting = (ws.connectionState is CoreConnectionState.Connecting && host.isActive) ||
                (host.isOnline && state == null && runtime.resolveRouteTarget(host.id)?.remoteMachine != null)
            return if (connecting) base.copy(connecting = true, reading = host.isOnline && state == null)
            else base.copy(phase = BotRosterPhase.FAILED, error = "Unavailable while ${host.name} is offline")
        }
        if (state.error != null) return base.copy(phase = BotRosterPhase.FAILED, connected = true, error = state.error)
        if (!state.ready) return base.copy(connected = true, reading = true)
        val profiles = state.profiles.values
        val sessionByBotId = HashMap<String, String>(profiles.size * 2)
        val wantedSessions = HashSet<String>(profiles.size * 2)
        for (profile in profiles) {
            val session = HostScopedThreadId.format(host.id, profile.session)
            sessionByBotId[profile.entry.id] = session
            wantedSessions.add(session)
        }
        val bySessionId = HashMap<String, ThreadSummary>(wantedSessions.size * 2)
        val ownedAsksByBotId = HashMap<String, Int>()
        for (card in ws.threads) {
            if (card.environmentId != host.id) continue
            if (card.id in wantedSessions) bySessionId[card.id] = card
            val ownerBotId = card.botId
            if (ownerBotId != null && card.needsAttention && !card.isArchived && card.id != sessionByBotId[ownerBotId]) {
                ownedAsksByBotId[ownerBotId] = (ownedAsksByBotId[ownerBotId] ?: 0) + 1
            }
        }
        val entries = profiles.sortedByDescending { it.entry.isMain }.map { profile ->
            val session = sessionByBotId.getValue(profile.entry.id)
            val card = bySessionId[session]
            profile.entry.copy(
                hasSession = true,
                sessionArchived = card?.isArchived == true,
                waiting = card?.needsAttention == true,
                working = card?.isRunning == true,
                startedAtMs = card?.activeRunStartedAtMs,
                latestAnswer = card?.lastMessagePreview,
                ownedAsks = ownedAsksByBotId[profile.entry.id] ?: 0,
            )
        }
        return base.copy(entries = entries, phase = BotRosterPhase.READY, connected = true,
            supportsMembers = true, canCreate = writable(state))
    }

    private fun writable(state: BotMachine) = state.ready && state.operate &&
        (state.models.isNotEmpty() || state.profiles.values.any { it.entry.isMain && it.modelJson != null })

    private fun live(id: String): BotMachine? {
        if (id.isBlank() || !paired(id)) return null
        val host = workspace.value.hosts.find { it.id == id } ?: return null
        if (!host.isOnline || host.authExpired) return null
        return machines.value[id]?.takeIf { it.ready && it.socket == runtime.resolveAttachedSocket(id)?.socketId }
    }

    override fun selectBotRosterMachine(id: String?): CoreActionResult {
        if (id != null) {
            val host = workspace.value.hosts.find { it.id == id }
            val route = runtime.resolveRouteTarget(id)
            if (host == null || (!paired(id) && route?.remoteMachine == null)) {
                return CoreActionResult.Unavailable("Pair this computer to view its bots.")
            }
            selected.value = id
            if (!paired(id) && route?.remoteMachine != null) {
                fetchRemoteFleetBots(id, host.name, route)
            }
            return CoreActionResult.Accepted
        }
        selected.value = null
        return CoreActionResult.Accepted
    }

    private val remoteBotsInFlight = java.util.concurrent.ConcurrentHashMap.newKeySet<String>()
    private val remoteBotsLastFetchMs = java.util.concurrent.ConcurrentHashMap<String, Long>()

    private fun fetchRemoteFleetBots(
        machineId: String,
        machineLabel: String,
        route: LiveGoatCoreClientRuntime.ResolvedRouteTarget,
        force: Boolean = false,
    ) {
        val remote = route.remoteMachine ?: return
        val hubSocket = runtime.resolveAttachedSocket(route.transportEnvironmentId)?.socketId ?: return
        val nowMs = runtime.clockMs()
        val lastMs = remoteBotsLastFetchMs[machineId]
        if (!force && lastMs != null && nowMs - lastMs < REMOTE_BOTS_COOLDOWN_MS) return
        if (!remoteBotsInFlight.add(machineId)) return
        runtime.scope.launch {
            try {
                val params = JSONObject().put(
                    "machine",
                    JSONObject().put("nodeId", remote.first).put("name", remote.second),
                )
                when (val res = runtime.performCanonicalRpc(route.transportEnvironmentId, "list_bots", params, UUID.randomUUID().toString())) {
                    is CoreValueResult.Failure -> {
                        runtime.frames.botRoster.failRemoteBots(machineId, hubSocket, machineLabel, res.message)
                    }
                    is CoreValueResult.Success -> {
                        val root = runCatching { JSONObject(res.value) }.getOrNull()
                        val arr = root?.optJSONArray("bots") ?: root?.optJSONObject("value")?.optJSONArray("bots")
                        if (arr == null) {
                            runtime.frames.botRoster.failRemoteBots(machineId, hubSocket, machineLabel, "Could not read bots from $machineLabel.")
                            return@launch
                        }
                        val parsed = buildList(arr.length()) {
                            for (i in 0 until arr.length()) {
                                val row = arr.optJSONObject(i) ?: continue
                                if (row.string("archivedAt") != null) continue
                                val botId = row.string("botId") ?: continue
                                runtime.frames.botRoster.parseProfile(row, botId)?.let(::add)
                            }
                        }
                        remoteBotsLastFetchMs[machineId] = runtime.clockMs()
                        runtime.frames.botRoster.publishRemoteBots(machineId, hubSocket, machineLabel, parsed)
                    }
                }
            } finally {
                remoteBotsInFlight.remove(machineId)
            }
        }
    }

    override suspend fun retryBotRoster(): CoreActionResult {
        val id = selected.value ?: botRoster.value.environmentId ?: return CoreActionResult.Unavailable("No computer selected.")
        val host = workspace.value.hosts.find { it.id == id && !it.authExpired }
            ?: return CoreActionResult.Unavailable("Pair this computer to view its bots.")
        if (!paired(id)) {
            val route = runtime.resolveRouteTarget(id)
                ?: return CoreActionResult.Unavailable("Pair this computer to view its bots.")
            fetchRemoteFleetBots(id, host.name, route, force = true)
            return CoreActionResult.Accepted
        }
        return reconnect(id)
    }

    override fun botCreationAvailability(id: String): BotCreationAvailability {
        val state = live(id) ?: return BotCreationAvailability(false, "Connect this computer and sync its bots first.")
        if (!state.operate) return BotCreationAvailability(false, "You don't have permission to add bots on this computer.")
        if (!writable(state)) return BotCreationAvailability(false, "No bot model is available.")
        return BotCreationAvailability(true)
    }

    override fun botCreationCapabilities(environmentId: String): BotCreationCapabilities {
        val state = live(environmentId)?.takeIf(::writable) ?: return BotCreationCapabilities()
        return BotCreationCapabilities(models = state.models.isNotEmpty(), accent = true, generateAvatar = true, uploadAvatar = true)
    }

    override fun botCreationModels(environmentId: String) = live(environmentId)?.models?.values.orEmpty().toList()

    override suspend fun createBot(environmentId: String, name: String, purpose: String, avatar: String, requestId: String) =
        createBotWithProfile(environmentId, BotCreationProfile(name, purpose, avatar), requestId)

    override suspend fun createBotWithProfile(environmentId: String, profile: BotCreationProfile, requestId: String): CoreValueResult<BotCreationResult> {
        val state = live(environmentId)?.takeIf(::writable)
            ?: return CoreValueResult.Failure("This computer is unavailable for bot creation.", true)
        val selection = if (profile.modelId != null) state.models[profile.modelId]?.id
            else state.profiles.values.singleOrNull { it.entry.isMain }?.modelJson
        if (selection == null) return CoreValueResult.Failure("Choose an available bot model.")
        if (requestId.isBlank() || profile.name.isBlank() ||
            (profile.color != null && !HEX_COLOR_REGEX.matches(profile.color)) ||
            (profile.avatarImageUrl != null && !avatarPath.matches(profile.avatarImageUrl)) ||
            (profile.avatarCrop != null && (profile.avatarImageUrl == null || profile.avatarCrop !in setOf("circle", "rounded", "square")))
        ) return CoreValueResult.Failure("Invalid bot profile.")
        val face = JSONObject().apply {
            put("shape", profile.avatar.trim().ifEmpty { "circle" })
            put("color", profile.color ?: "#64748B") // botMethods.ts DEFAULT_FACE_COLOR
            put("goat", profile.avatar == "goat")
            put("imageUrl", profile.avatarImageUrl)
            put("imageCrop", profile.avatarCrop)
        }
        val params = JSONObject().put("name", profile.name.trim()).put("purpose", profile.purpose)
            .put("face", face).put("modelSelection", JSONObject(selection))
        val response = runtime.performCanonicalRpc(environmentId, "create_bot", params, requestId)
        if (response is CoreValueResult.Failure) return response
        val result = runCatching { JSONObject((response as CoreValueResult.Success).value) }.getOrNull()
        val bot = result?.optJSONObject("bot")
        val key = bot?.string("botId") ?: result?.string("botId")
        val thread = bot?.string("sessionThreadId") ?: result?.string("threadId")
        if (key == null || thread == null || live(environmentId)?.socket != state.socket) {
            return CoreValueResult.Failure("Couldn't confirm bot creation. Check your bots before retrying.")
        }
        return CoreValueResult.Success(BotCreationResult(key, thread))
    }

    override suspend fun botAvatarImage(environmentId: String, url: String): ByteArray {
        if (live(environmentId) != null) {
            return avatarCache.getOrFetch(environmentId, url) { http.image(environmentId, url) }
        }
        val relay = runtime.frames.fleetState.findTransportForPoolHub(environmentId, runtime::isConnected)
        check(relay != null) { "Computer unavailable." }
        val (transportEnv, _) = relay
        return avatarCache.getOrFetch(environmentId, url) {
            http.image(transportEnv, url, machineNodeId = environmentId)
        }
    }

    override suspend fun uploadBotAvatar(environmentId: String, bytes: ByteArray, mimeType: String): String {
        require(bytes.size in 1..LivePenHttp.MAX_AVATAR_BYTES && mimeType in setOf("image/png", "image/jpeg", "image/gif", "image/webp")) {
            "Select a PNG, JPEG, GIF or WebP image up to 5 MB."
        }
        return post(environmentId, "/api/bots/avatars", mimeType, bytes).avatar()
    }

    override suspend fun generateBotAvatar(environmentId: String, prompt: String): String {
        require(prompt.isNotBlank()) { "Describe the bot face." }
        val state = checkNotNull(live(environmentId)) { "Computer unavailable." }
        val body = JSONObject().put("prompt", prompt.trim()).put("aspectRatio", "1:1")
        val item = post(environmentId, "/api/media-gen/generate-image", "application/json", body.toString().toByteArray())
            .string("libraryItemId")
        check(item != null && live(environmentId)?.socket == state.socket) { "Could not generate a bot avatar." }
        val adopt = JSONObject().put("libraryItemId", item).toString().toByteArray()
        return post(environmentId, "/api/bots/avatars/from-media", "application/json", adopt).avatar()
    }

    private suspend fun post(id: String, path: String, type: String, bytes: ByteArray): JSONObject {
        val state = checkNotNull(live(id)?.takeIf(::writable)) { "Bot creation unavailable." }
        val (status, response) = http.post(id, path, type, bytes, state.socket)
        check(status in 200..299) { "Avatar request failed." }
        return runCatching { JSONObject(response) }.getOrNull() ?: error("Invalid avatar response.")
    }

    private fun JSONObject.avatar() = string("avatarPath")?.takeIf(avatarPath::matches) ?: error("Invalid bot avatar.")

    private companion object {
        const val REMOTE_BOTS_COOLDOWN_MS: Long = 15_000L
        val HEX_COLOR_REGEX = Regex("#[0-9a-fA-F]{6}")
    }
}
