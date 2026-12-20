package si.goat.mobile.features.bots

import kotlinx.coroutines.ExperimentalForInheritanceCoroutinesApi
import kotlinx.coroutines.flow.FlowCollector
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject
import java.net.URLEncoder
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicInteger
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.transport.FleetKeyValueStore
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.ffi.LivePenHttp
import si.goat.mobile.core.rpc.PoolOwnerRecord
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot

/**
 * Offline cold-start persistence for bot roster entries and last summaries (`keptSummaryPersistence` parity).
 * Stores a compact JSON snapshot per `environmentId` with a bounded TTL so the Bots tab can render
 * cached bots and last reply summaries immediately on Frame 0 before fleet hosts finish connecting.
 */
internal class BotRosterPersistence(
    private val clockMs: () -> Long = System::currentTimeMillis,
) {
    internal data class CachedRoster(
        val environmentId: String,
        val computerLabel: String,
        val entries: List<BotRosterEntry>,
        val savedAtMs: Long,
    )

    private val memory = ConcurrentHashMap<String, CachedRoster>()
    @Volatile private var backingStore: FleetKeyValueStore? = null

    fun attachStore(store: FleetKeyValueStore) {
        backingStore = store
    }

    fun save(environmentId: String, computerLabel: String, entries: List<BotRosterEntry>) {
        if (environmentId.isBlank() || entries.isEmpty()) return
        val record = CachedRoster(
            environmentId = environmentId,
            computerLabel = computerLabel,
            entries = entries,
            savedAtMs = clockMs(),
        )
        memory[environmentId] = record
        backingStore?.put(storageKey(environmentId), encode(record))
    }

    fun load(environmentId: String): CachedRoster? {
        if (environmentId.isBlank()) return null
        val now = clockMs()
        memory[environmentId]?.let { cached ->
            if (now - cached.savedAtMs <= TTL_MS) return cached
            memory.remove(environmentId)
        }
        val raw = backingStore?.get(storageKey(environmentId))?.takeIf { it.isNotBlank() } ?: return null
        val decoded = decode(environmentId, raw) ?: return null
        if (now - decoded.savedAtMs > TTL_MS) {
            clear(environmentId)
            return null
        }
        memory[environmentId] = decoded
        return decoded
    }

    fun clear(environmentId: String) {
        if (environmentId.isBlank()) return
        memory.remove(environmentId)
        backingStore?.put(storageKey(environmentId), "")
    }

    private fun storageKey(environmentId: String): String = "$KEY_PREFIX$environmentId"

    companion object {
        private const val KEY_PREFIX = "goat.bot.roster.summary.v1."
        private const val TTL_MS: Long = 7L * 24L * 60L * 60L * 1000L

        val shared: BotRosterPersistence = BotRosterPersistence()

        internal fun encode(record: CachedRoster): String {
            val arr = JSONArray()
            for (entry in record.entries) {
                arr.put(
                    JSONObject().apply {
                        put("id", entry.id)
                        put("name", entry.name)
                        put("isMain", entry.isMain)
                        entry.purpose?.let { put("purpose", it) }
                        put("avatar", entry.avatar)
                        entry.avatarColor?.let { put("avatarColor", it) }
                        entry.avatarImageUrl?.let { put("avatarImageUrl", it) }
                        entry.avatarCrop?.let { put("avatarCrop", it) }
                        put("hasSession", entry.hasSession)
                        put("sessionArchived", entry.sessionArchived)
                        entry.latestAnswer?.let { put("latestAnswer", it) }
                    },
                )
            }
            return JSONObject()
                .put("label", record.computerLabel)
                .put("savedAtMs", record.savedAtMs)
                .put("entries", arr)
                .toString()
        }

        internal fun decode(environmentId: String, raw: String): CachedRoster? {
            val root = runCatching { JSONObject(raw) }.getOrNull() ?: return null
            val savedAt = root.optLong("savedAtMs", 0L)
            if (savedAt <= 0L) return null
            val label = root.optString("label", "")
            val arr = root.optJSONArray("entries") ?: return null
            val entries = buildList(arr.length()) {
                for (i in 0 until arr.length()) {
                    val obj = arr.optJSONObject(i) ?: continue
                    val id = obj.string("id") ?: continue
                    val name = obj.string("name") ?: continue
                    add(
                        BotRosterEntry(
                            id = id,
                            name = name,
                            isMain = obj.optBoolean("isMain", false),
                            purpose = obj.string("purpose"),
                            avatar = obj.optString("avatar", ""),
                            avatarColor = obj.string("avatarColor"),
                            avatarImageUrl = obj.string("avatarImageUrl")?.takeIf(avatarPath::matches),
                            avatarCrop = obj.string("avatarCrop"),
                            hasSession = obj.optBoolean("hasSession", true),
                            sessionArchived = obj.optBoolean("sessionArchived", false),
                            latestAnswer = obj.string("latestAnswer"),
                        ),
                    )
                }
            }
            if (entries.isEmpty()) return null
            return CachedRoster(
                environmentId = environmentId,
                computerLabel = label,
                entries = entries,
                savedAtMs = savedAt,
            )
        }
    }
}

internal class LiveBotRoster(
    private val runtime: LiveGoatCoreClientRuntime,
    private val workspace: StateFlow<WorkspaceSnapshot>,
    private val paired: (String) -> Boolean,
    private val reconnect: suspend (String) -> CoreActionResult,
    private val http: LivePenHttp,
    private val avatarCache: LiveBotAvatarCache = LiveBotAvatarCache(),
    private val persistence: BotRosterPersistence = BotRosterPersistence.shared,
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
        if (host.authExpired) {
            persistence.clear(host.id)
            return base.copy(phase = BotRosterPhase.REFUSED, refusedBy = host.name, canRetry = false)
        }
        val cached = persistence.load(host.id)
        if (!host.isOnline || state == null) {
            val connecting = (ws.connectionState is CoreConnectionState.Connecting && host.isActive) ||
                (host.isOnline && state == null && isActiveReadyPoolHub(host.id) != null)
            if (cached != null) {
                return base.copy(
                    entries = cached.entries,
                    phase = BotRosterPhase.READY,
                    connected = false,
                    connecting = connecting,
                    reading = host.isOnline && state == null,
                    supportsMembers = true,
                    canCreate = false,
                )
            }
            return if (connecting) base.copy(connecting = true, reading = host.isOnline && state == null)
            else base.copy(phase = BotRosterPhase.FAILED, error = "Unavailable while ${host.name} is offline")
        }
        if (state.error != null) return base.copy(phase = BotRosterPhase.FAILED, connected = true, error = state.error)
        if (!state.ready) {
            if (cached != null) {
                return base.copy(
                    entries = cached.entries,
                    phase = BotRosterPhase.READY,
                    connected = true,
                    reading = true,
                    supportsMembers = true,
                    canCreate = false,
                )
            }
            return base.copy(connected = true, reading = true)
        }
        val profiles = state.profiles.values
        if (profiles.isEmpty() && !state.didReset && cached != null) {
            return base.copy(
                entries = cached.entries,
                phase = BotRosterPhase.READY,
                connected = true,
                supportsMembers = true,
                canCreate = writable(state) || resolveReadyPoolHubWriteTarget(host.id) != null,
            )
        }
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
        if (entries.isNotEmpty()) {
            persistence.save(host.id, host.name, entries)
        } else if (state.didReset) {
            persistence.clear(host.id)
        }
        return base.copy(
            entries = entries,
            phase = BotRosterPhase.READY,
            connected = true,
            supportsMembers = true,
            canCreate = writable(state) || resolveReadyPoolHubWriteTarget(host.id) != null,
        )
    }

    private fun writable(state: BotMachine) = state.ready && state.operate &&
        (state.models.isNotEmpty() || state.profiles.values.any { it.entry.isMain && it.modelJson != null })

    private fun live(id: String): BotMachine? {
        if (id.isBlank() || !paired(id)) return null
        val host = workspace.value.hosts.find { it.id == id } ?: return null
        if (!host.isOnline || host.authExpired) return null
        return machines.value[id]?.takeIf { it.ready && it.socket == runtime.resolveAttachedSocket(id)?.socketId }
    }

    /**
     * Checks whether [machineId] is the active **Ready Pool Hub** reachable via a connected paired host
     * (`P1-16`; Rust `phone_roster.rs:135-146` denies `list_bots { machine }` for non-Hub peers).
     */
    private fun isActiveReadyPoolHub(machineId: String): Pair<String, PoolOwnerRecord>? {
        val relay = runtime.frames.fleetState.findTransportForPoolHub(machineId, runtime::isConnected) ?: return null
        val (transportEnv, status) = relay
        val owner = status.poolOwner ?: return null
        if (!owner.isReady || owner.nodeId != machineId) return null
        return transportEnv to owner
    }

    private data class PoolHubWriteTarget(
        val transportEnvId: String,
        val hubSocket: String,
        val targetNodeId: String,
        val targetName: String,
        val poolOwner: PoolOwnerRecord,
        val transportMachine: BotMachine,
        val remoteState: BotMachine,
    )

    private fun resolveReadyPoolHubWriteTarget(id: String): PoolHubWriteTarget? {
        if (id.isBlank() || paired(id)) return null
        val (transportEnv, owner) = isActiveReadyPoolHub(id) ?: return null
        val hubSocket = runtime.resolveAttachedSocket(transportEnv)?.socketId ?: return null
        val transportMachine = machines.value[transportEnv]?.takeIf { it.socket == hubSocket && it.operate } ?: return null
        val remoteState = machines.value[id]?.takeIf { it.ready && it.socket == hubSocket } ?: return null
        val hasModel = remoteState.models.isNotEmpty() ||
            transportMachine.models.isNotEmpty() ||
            remoteState.profiles.values.any { it.entry.isMain && it.modelJson != null }
        if (!hasModel) return null
        val targetName = workspace.value.hosts.find { it.id == id }?.name ?: id
        return PoolHubWriteTarget(
            transportEnvId = transportEnv,
            hubSocket = hubSocket,
            targetNodeId = id,
            targetName = targetName,
            poolOwner = owner,
            transportMachine = transportMachine,
            remoteState = remoteState,
        )
    }

    override fun selectBotRosterMachine(id: String?): CoreActionResult {
        if (id != null) {
            val host = workspace.value.hosts.find { it.id == id }
            val readyHub = isActiveReadyPoolHub(id)
            val route = runtime.resolveRouteTarget(id)
            if (host == null || (!paired(id) && readyHub == null && route?.remoteMachine == null)) {
                return CoreActionResult.Unavailable("Pair this computer to view its bots.")
            }
            selected.value = id
            if (!paired(id) && readyHub != null) {
                fetchRemoteHubBots(id, host.name, readyHub.first)
            }
            return CoreActionResult.Accepted
        }
        selected.value = null
        return CoreActionResult.Accepted
    }

    private data class RemoteBotHydrationTask(
        val machineId: String,
        val machineLabel: String,
        val transportEnvId: String,
        val force: Boolean,
    )

    private val remoteBotsLock = Any()
    private val remoteBotsPendingQueue = ArrayDeque<RemoteBotHydrationTask>()
    private val remoteBotsInFlight = ConcurrentHashMap.newKeySet<String>()
    private val remoteBotsLastFetchMs = ConcurrentHashMap<String, Long>()

    internal fun enqueueRemoteHubBotHydration(
        machineId: String,
        machineLabel: String,
        transportEnvId: String,
        force: Boolean = false,
    ) {
        val cleanId = machineId.trim()
        if (cleanId.isEmpty()) return
        val activeId = selected.value ?: runtime.activeEnvironmentId
        val prioritized = cleanId == activeId
        synchronized(remoteBotsLock) {
            if (remoteBotsInFlight.contains(cleanId)) return
            val existingIdx = remoteBotsPendingQueue.indexOfFirst { it.machineId == cleanId }
            val task = RemoteBotHydrationTask(cleanId, machineLabel, transportEnvId, force)
            if (existingIdx >= 0) {
                if (prioritized && existingIdx > 0) {
                    remoteBotsPendingQueue.removeAt(existingIdx)
                    remoteBotsPendingQueue.addFirst(task)
                } else if (force && !remoteBotsPendingQueue[existingIdx].force) {
                    remoteBotsPendingQueue[existingIdx] = task
                }
            } else if (prioritized) {
                // Build 7 P0: active/selected machine ALWAYS hydrates at index 0 ahead of background fleet hosts.
                remoteBotsPendingQueue.addFirst(task)
            } else {
                remoteBotsPendingQueue.addLast(task)
            }
        }
        drainRemoteBotHydrationQueue()
    }

    private fun drainRemoteBotHydrationQueue() {
        while (true) {
            val next = synchronized(remoteBotsLock) {
                if (remoteBotsInFlight.size >= MAX_CONCURRENT_REMOTE_BOT_HYDRATIONS) return
                var candidate: RemoteBotHydrationTask? = null
                while (remoteBotsPendingQueue.isNotEmpty() && candidate == null) {
                    val popped = remoteBotsPendingQueue.removeFirst()
                    if (remoteBotsInFlight.add(popped.machineId)) {
                        candidate = popped
                    }
                }
                candidate
            } ?: return
            launchRemoteHubBotsFetch(next)
        }
    }

    private fun fetchRemoteHubBots(
        machineId: String,
        machineLabel: String,
        transportEnvId: String,
        force: Boolean = false,
    ) {
        enqueueRemoteHubBotHydration(machineId, machineLabel, transportEnvId, force)
    }

    private fun launchRemoteHubBotsFetch(task: RemoteBotHydrationTask) {
        val machineId = task.machineId
        val machineLabel = task.machineLabel
        val transportEnvId = task.transportEnvId
        val force = task.force
        // Strictly allow `list_bots { machine }` ONLY for the active Ready Pool Hub (`P1-16`).
        val readyHub = isActiveReadyPoolHub(machineId)
        val hubEnv = readyHub?.first?.ifBlank { transportEnvId }
        val hubSocket = hubEnv?.let { runtime.resolveAttachedSocket(it)?.socketId }
        val nowMs = runtime.clockMs()
        val lastMs = remoteBotsLastFetchMs[machineId]
        if (readyHub == null || hubEnv == null || hubSocket == null ||
            (!force && lastMs != null && nowMs - lastMs < REMOTE_BOTS_COOLDOWN_MS)
        ) {
            remoteBotsInFlight.remove(machineId)
            drainRemoteBotHydrationQueue()
            return
        }
        runtime.scope.launch {
            try {
                val params = JSONObject().put(
                    "machine",
                    JSONObject().put("nodeId", machineId).put("name", machineLabel),
                )
                when (val res = runtime.performCanonicalRpc(hubEnv, "list_bots", params, UUID.randomUUID().toString())) {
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
                drainRemoteBotHydrationQueue()
            }
        }
    }

    override suspend fun retryBotRoster(): CoreActionResult {
        val id = selected.value ?: botRoster.value.environmentId ?: return CoreActionResult.Unavailable("No computer selected.")
        val host = workspace.value.hosts.find { it.id == id && !it.authExpired }
            ?: return CoreActionResult.Unavailable("Pair this computer to view its bots.")
        if (!paired(id)) {
            val readyHub = isActiveReadyPoolHub(id)
                ?: return CoreActionResult.Unavailable("Pair this computer to view its bots.")
            fetchRemoteHubBots(id, host.name, readyHub.first, force = true)
            return CoreActionResult.Accepted
        }
        return reconnect(id)
    }

    override fun botCreationAvailability(id: String): BotCreationAvailability {
        val directState = live(id)
        if (directState != null) {
            if (!directState.operate) return BotCreationAvailability(false, "You don't have permission to add bots on this computer.")
            if (!writable(directState)) return BotCreationAvailability(false, "No bot model is available.")
            return BotCreationAvailability(true)
        }
        if (resolveReadyPoolHubWriteTarget(id) != null) {
            return BotCreationAvailability(true)
        }
        return BotCreationAvailability(false, "Connect this computer and sync its bots first.")
    }

    override fun botCreationCapabilities(environmentId: String): BotCreationCapabilities {
        val state = live(environmentId)?.takeIf(::writable)
        if (state != null) {
            return BotCreationCapabilities(models = state.models.isNotEmpty(), accent = true, generateAvatar = true, uploadAvatar = true)
        }
        val hubTarget = resolveReadyPoolHubWriteTarget(environmentId) ?: return BotCreationCapabilities()
        val hasModels = hubTarget.remoteState.models.isNotEmpty() || hubTarget.transportMachine.models.isNotEmpty()
        return BotCreationCapabilities(models = hasModels, accent = true, generateAvatar = true, uploadAvatar = true)
    }

    override fun botCreationModels(environmentId: String): List<BotCreationModel> {
        live(environmentId)?.models?.values?.toList()?.let { return it }
        val hubTarget = resolveReadyPoolHubWriteTarget(environmentId) ?: return emptyList()
        return (hubTarget.remoteState.models.values.ifEmpty { hubTarget.transportMachine.models.values }).toList()
    }

    override suspend fun createBot(environmentId: String, name: String, purpose: String, avatar: String, requestId: String) =
        createBotWithProfile(environmentId, BotCreationProfile(name, purpose, avatar), requestId)

    override suspend fun createBotWithProfile(environmentId: String, profile: BotCreationProfile, requestId: String): CoreValueResult<BotCreationResult> {
        val directState = live(environmentId)?.takeIf(::writable)
        val hubTarget = if (directState == null) resolveReadyPoolHubWriteTarget(environmentId) else null
        if (directState == null && hubTarget == null) {
            return CoreValueResult.Failure("This computer is unavailable for bot creation.", true)
        }
        val models = directState?.models
            ?: hubTarget?.remoteState?.models?.ifEmpty { hubTarget.transportMachine.models }
            ?: emptyMap()
        val profiles = directState?.profiles ?: hubTarget?.remoteState?.profiles ?: emptyMap()
        val selection = if (profile.modelId != null) models[profile.modelId]?.id
            else profiles.values.singleOrNull { it.entry.isMain }?.modelJson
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
            .put("face", face).put("modelSelection", JSONObject(selection)).apply {
                if (hubTarget != null) {
                    put("machine", JSONObject().put("nodeId", hubTarget.targetNodeId).put("name", hubTarget.targetName))
                    put("expectedPoolOwner", hubTarget.poolOwner.toExpectedPoolOwnerJson())
                }
            }
        val transportEnv = hubTarget?.transportEnvId ?: environmentId
        val expectedSocket = directState?.socket ?: hubTarget!!.hubSocket
        val response = runtime.performCanonicalRpc(transportEnv, "create_bot", params, requestId)
        if (response is CoreValueResult.Failure) return response
        val result = runCatching { JSONObject((response as CoreValueResult.Success).value) }.getOrNull()
        val bot = result?.optJSONObject("bot")
        val key = bot?.string("botId") ?: result?.string("botId")
        val thread = bot?.string("sessionThreadId") ?: result?.string("threadId")
        val socketStillValid = if (directState != null) {
            live(environmentId)?.socket == expectedSocket
        } else {
            runtime.resolveAttachedSocket(transportEnv)?.socketId == expectedSocket
        }
        if (key == null || thread == null || !socketStillValid) {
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
        val directState = live(environmentId)
        val hubTarget = if (directState == null) resolveReadyPoolHubWriteTarget(environmentId) else null
        check(directState != null || hubTarget != null) { "Computer unavailable." }
        val expectedSocket = directState?.socket ?: hubTarget!!.hubSocket
        val transportEnv = hubTarget?.transportEnvId ?: environmentId
        val body = JSONObject().put("prompt", prompt.trim()).put("aspectRatio", "1:1")
        val item = post(environmentId, "/api/media-gen/generate-image", "application/json", body.toString().toByteArray())
            .string("libraryItemId")
        val socketValid = if (directState != null) {
            live(environmentId)?.socket == expectedSocket
        } else {
            runtime.resolveAttachedSocket(transportEnv)?.socketId == expectedSocket
        }
        check(item != null && socketValid) { "Could not generate a bot avatar." }
        val adopt = JSONObject().put("libraryItemId", item).toString().toByteArray()
        return post(environmentId, "/api/bots/avatars/from-media", "application/json", adopt).avatar()
    }

    private suspend fun post(id: String, path: String, type: String, bytes: ByteArray): JSONObject {
        val directState = live(id)?.takeIf(::writable)
        if (directState != null) {
            val (status, response) = http.post(id, path, type, bytes, directState.socket)
            check(status in 200..299) { "Avatar request failed." }
            return runCatching { JSONObject(response) }.getOrNull() ?: error("Invalid avatar response.")
        }
        val hubTarget = checkNotNull(resolveReadyPoolHubWriteTarget(id)) { "Bot creation unavailable." }
        val queryPath = "$path?machine=${URLEncoder.encode(hubTarget.targetNodeId, "UTF-8")}"
        val (status, response) = http.post(hubTarget.transportEnvId, queryPath, type, bytes, hubTarget.hubSocket)
        check(status in 200..299) { "Avatar request failed." }
        return runCatching { JSONObject(response) }.getOrNull() ?: error("Invalid avatar response.")
    }

    private fun JSONObject.avatar() = string("avatarPath")?.takeIf(avatarPath::matches) ?: error("Invalid bot avatar.")

    private companion object {
        const val REMOTE_BOTS_COOLDOWN_MS: Long = 15_000L
        const val MAX_CONCURRENT_REMOTE_BOT_HYDRATIONS: Int = 3
        val HEX_COLOR_REGEX = Regex("#[0-9a-fA-F]{6}")
    }
}
