package si.goat.mobile.features.bots

import kotlinx.coroutines.ExperimentalForInheritanceCoroutinesApi
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.FlowCollector
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.launch
import org.json.JSONObject
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicInteger
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.GoatCoreLog
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.HostStatusRecord
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.ffi.LivePenHttp
import si.goat.mobile.core.rpc.PoolOwnerRecord
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.bots.chat.GoatBotOnScreenTracker
import si.goat.mobile.features.bots.face.BotFaceInput
import si.goat.mobile.features.bots.face.botFaceInput
import si.goat.mobile.features.bots.face.workersBySession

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
    private val syncVersion = runtime.frames.botRoster.syncVersion
    private val activeCollectors = AtomicInteger(0)
    private val sharedRoster: StateFlow<BotRosterSnapshot> = combine(
        selected,
        workspace,
        machines,
        syncVersion,
        GoatBotOnScreenTracker.current,
    ) { sel, ws, states, _, _ ->
        snapshot(sel, ws, states)
    }.stateIn(runtime.scope, SharingStarted.WhileSubscribed(5_000L), BotRosterSnapshot())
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

    private fun hasAvailableBots(hostId: String, states: Map<String, BotMachine>): Boolean {
        if (runtime.frames.botRoster.isPoolSecondary(hostId)) return false
        val st = states[hostId]
        if (st != null && st.error == null && !st.resetAfterReady && (st.ready || st.profiles.isNotEmpty())) {
            return true
        }
        return persistence.load(hostId) != null
    }

    private fun resolveRemotePoolHubTarget(hostId: String, ws: WorkspaceSnapshot): Triple<String, String, Boolean>? {
        if (!runtime.frames.botRoster.isPoolSecondary(hostId)) return null
        val owner = runtime.frames.botRoster.poolOwnerFor(hostId) ?: return null
        val canonicalEnv = runtime.frames.localNodeIdToEnvironmentIdSnapshot()[owner.nodeId]
        if (canonicalEnv != null && canonicalEnv != hostId && paired(canonicalEnv)) {
            val hubHost = ws.hosts.find { it.id == canonicalEnv }
            return Triple(canonicalEnv, hubHost?.name ?: canonicalEnv, false)
        }
        val label = ws.hosts.find { it.id == owner.nodeId }?.name
            ?: runtime.frames.fleetState.allMachines().firstOrNull { it.nodeId == owner.nodeId }?.name
            ?: owner.nodeId
        return Triple(owner.nodeId, label, true)
    }

    private fun snapshot(id: String?, ws: WorkspaceSnapshot, states: Map<String, BotMachine>): BotRosterSnapshot {
        val initialHost = if (id != null) {
            ws.hosts.find { it.id == id }
        } else {
            val active = ws.hosts.find { it.isActive }
            // Never let 1 slow/offline/secondary active peer out of 20 trap the default Bots tab when
            // another connected non-secondary host already has bots ready or arrived.
            when {
                active != null && (active.authExpired || (active.isOnline && hasAvailableBots(active.id, states))) -> active
                else -> ws.hosts.firstOrNull { !it.authExpired && it.isOnline && hasAvailableBots(it.id, states) }
                    ?: active
                    ?: ws.hosts.firstOrNull { !it.authExpired && it.isOnline }
                    ?: ws.hosts.singleOrNull()
            }
        }
        if (initialHost == null) return BotRosterSnapshot(catalogLoading = ws.isLoading)
        val poolRedirect = resolveRemotePoolHubTarget(initialHost.id, ws)
        val effectiveEnvId = poolRedirect?.first ?: initialHost.id
        val effectiveLabel = poolRedirect?.second ?: initialHost.name
        val isRemotePoolTarget = poolRedirect?.third == true
        val effectiveOnline = if (isRemotePoolTarget) initialHost.isOnline else (ws.hosts.find { it.id == effectiveEnvId }?.isOnline ?: initialHost.isOnline)
        val authExpired = if (isRemotePoolTarget) initialHost.authExpired else (ws.hosts.find { it.id == effectiveEnvId }?.authExpired ?: initialHost.authExpired)
        val state = states[effectiveEnvId]
        val base = BotRosterSnapshot(
            environmentId = effectiveEnvId,
            computerLabel = effectiveLabel,
            canRetry = paired(effectiveEnvId) || isRemotePoolTarget,
        )
        if (authExpired) {
            persistence.clear(effectiveEnvId)
            return base.copy(phase = BotRosterPhase.REFUSED, refusedBy = effectiveLabel, canRetry = false)
        }
        val cached = persistence.load(effectiveEnvId)
        val remoteHubSyncing = runtime.frames.botRoster.isRemoteHubSyncing(effectiveEnvId) ||
            (isRemotePoolTarget && effectiveOnline && state == null)
        if (remoteHubSyncing && (state == null || (!state.ready && state.profiles.isEmpty()))) {
            return if (cached != null) {
                base.copy(entries = cached.entries.withFace(connecting = true), phase = BotRosterPhase.READY, connected = true, connecting = true, reading = true, supportsMembers = true)
            } else {
                base.copy(phase = BotRosterPhase.PENDING, connected = true, connecting = true, reading = true)
            }
        }
        if (!effectiveOnline || state == null) {
            val connecting = (ws.connectionState is CoreConnectionState.Connecting && initialHost.isActive) ||
                (effectiveOnline && state == null && isActiveReadyPoolHub(effectiveEnvId) != null)
            if (cached != null) {
                return base.copy(
                    entries = cached.entries.withFace(connecting),
                    phase = BotRosterPhase.READY,
                    connected = false,
                    connecting = connecting,
                    reading = effectiveOnline && state == null,
                    supportsMembers = true,
                    canCreate = false,
                )
            }
            return if (connecting) base.copy(connecting = true, reading = effectiveOnline && state == null)
            else base.copy(phase = BotRosterPhase.FAILED, error = "Unavailable while $effectiveLabel is offline")
        }
        if (state.error != null) return base.copy(phase = BotRosterPhase.FAILED, connected = true, error = state.error)
        if (!state.ready) {
            if (state.resetAfterReady) {
                persistence.clear(effectiveEnvId)
                return base.copy(connected = true, reading = true)
            }
            // Once bot_changed frames arrive from a connected host, surface them immediately instead
            // of trapping the Bots tab on "Syncing..." while cards_caught_up waits on slow remote peers.
            if (state.profiles.isEmpty()) {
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
        }
        val profiles = state.profiles.values
        val isDirect = paired(effectiveEnvId) && !runtime.frames.botRoster.isPoolSecondary(effectiveEnvId)
        val ownerReady = runtime.frames.botRoster.poolOwnerFor(effectiveEnvId)?.isReady != false
        val canCreateOnEffective = isDirect && ownerReady && writable(state)
        // A computer reached through another one is asked by [botCreationAvailability].
        val createBlock = if (isDirect) state.createBlock ?: BotCreateBlock.NOT_KNOWN.takeIf { !ownerReady } else null
        if (profiles.isEmpty() && !state.didReset && cached != null) {
            return base.copy(
                entries = cached.entries,
                phase = BotRosterPhase.READY,
                connected = true,
                supportsMembers = true,
                canCreate = canCreateOnEffective,
                createBlock = createBlock,
            )
        }
        val sessionByBotId = profiles.associate { it.entry.id to HostScopedThreadId.format(effectiveEnvId, it.session) }
        val chats = profiles.flatMapTo(HashSet()) { profile -> (profile.chatTabs.map { it.threadId } + profile.session).map { HostScopedThreadId.format(effectiveEnvId, it) } }
        val cards = ws.threads.filter { it.environmentId == effectiveEnvId && (it.botId != null || it.id in chats) }
        val cardById = cards.associateBy { it.id }
        val workers = workersBySession(ws.threads, sessionByBotId.values.toSet())
        // The core trims ids.
        val profileById = profiles.associateBy { it.entry.id.trim() }
        // At launch the bots arrive before their cards. Until then each keeps its saved time, and with it its place.
        val savedTimes = cached?.entries.orEmpty().associate { it.id to it.lastActivityAtMs }
        val entries = rowsOf(effectiveEnvId, profiles.toList(), cards).mapNotNull { row ->
            val entry = profileById[row.botId]?.entry ?: return@mapNotNull null
            val session = sessionByBotId.getValue(entry.id)
            val card = cardById[session]
            entry.copy(
                hasSession = true,
                sessionArchived = row.sessionArchived,
                // The core counts a request of another chat as waiting too. The line under the name says how many of those there are.
                waiting = row.waiting && (row.ownedAsks == 0 || card?.needsAttention == true),
                working = row.working,
                startedAtMs = row.startedAtMs,
                latestAnswer = row.latestAnswer,
                lastActivityAtMs = row.lastActivityAtMs ?: savedTimes[entry.id],
                ownedAsks = row.ownedAsks,
                unread = row.unreadCount > 0,
                face = botFaceInput(
                    card = card?.takeUnless { it.isArchived },
                    workers = workers[session].orEmpty(),
                    waitingCount = row.ownedAsks,
                ),
            )
        }
        if (entries.isNotEmpty()) {
            persistence.save(effectiveEnvId, effectiveLabel, entries, debounceScope = runtime.scope)
        } else if (state.didReset && state.ready) {
            persistence.clear(effectiveEnvId)
        }
        return base.copy(
            entries = entries,
            phase = BotRosterPhase.READY,
            connected = true,
            reading = !state.ready,
            supportsMembers = true,
            canCreate = canCreateOnEffective,
            createBlock = createBlock,
        )
    }

    /** The last rows. The roster is read for every change of the workspace, and most of them are about other threads. */
    @Volatile
    private var latestRows: Pair<List<Any?>, List<BotRosterCore.Row>>? = null

    private fun rowsOf(environmentId: String, profiles: List<LiveBotProfile>, cards: List<ThreadSummary>): List<BotRosterCore.Row> {
        val onScreen = GoatBotOnScreenTracker.current.value
        val asked = listOf(environmentId, profiles, cards, onScreen)
        return latestRows?.takeIf { it.first == asked }?.second ?: BotRosterCore.rows(environmentId, profiles, cards, onScreen).also { latestRows = asked to it }
    }

    /** What the faces of a computer that is not reached say: that it connects, or nothing new. */
    private fun List<BotRosterEntry>.withFace(connecting: Boolean) =
        map { it.copy(face = BotFaceInput(connecting = connecting, away = !connecting)) }

    private fun writable(state: BotMachine) = state.createBlock == null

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
        val relay = runtime.frames.fleetState.findTransportForPoolHub(machineId, runtime::isDirectlyConnected) ?: return null
        val (transportEnv, status) = relay
        val owner = status.poolOwner ?: return null
        if (!owner.isReady || owner.nodeId != machineId) return null
        return transportEnv to owner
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

    /**
     * Immediately hydrates the remote Ready Pool Hub via `list_bots { machine }` when `host_status`
     * identifies a remote Pool Owner (`P0-4`), keeping `isBotsSyncing = true` until resolution.
     */
    internal fun onHostStatusUpdated(envId: String, status: HostStatusRecord) {
        LiveGoatBotOutbox.drain(runtime, envId)
        val owner = status.poolOwner ?: return
        if (!owner.isReady) return
        if (runtime.frames.isLocalEnvironmentNode(envId, owner.nodeId)) return
        val canonicalLocalHub = runtime.frames.localNodeIdToEnvironmentIdSnapshot()[owner.nodeId]
        if (canonicalLocalHub != null && paired(canonicalLocalHub) && runtime.isDirectlyConnected(canonicalLocalHub)) return
        val label = workspace.value.hosts.find { it.id == owner.nodeId }?.name
            ?: runtime.frames.fleetState.allMachines().firstOrNull { it.nodeId == owner.nodeId }?.name
            ?: owner.nodeId
        runtime.frames.botRoster.markRemoteHubSyncing(owner.nodeId, syncing = true)
        enqueueRemoteHubBotHydration(
            machineId = owner.nodeId,
            machineLabel = label,
            transportEnvId = envId,
            force = false,
        )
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
        val alreadyReadyOnSameSocket = machines.value[machineId]?.let { it.ready && it.socket == hubSocket } == true
        if (readyHub == null || hubEnv == null || hubSocket == null ||
            (!force && alreadyReadyOnSameSocket && lastMs != null && nowMs - lastMs < REMOTE_BOTS_COOLDOWN_MS)
        ) {
            runtime.frames.botRoster.markRemoteHubSyncing(machineId, syncing = false)
            remoteBotsInFlight.remove(machineId)
            drainRemoteBotHydrationQueue()
            return
        }
        runtime.frames.botRoster.markRemoteHubSyncing(machineId, syncing = true)
        runtime.scope.launch {
            try {
                val params = JSONObject().put(
                    "machine",
                    JSONObject().put("nodeId", machineId).put("name", machineLabel),
                )
                var lastError = "Could not read bots from $machineLabel."
                for (attempt in 0..MAX_REMOTE_BOTS_RETRIES) {
                    if (attempt > 0) {
                        delay(REMOTE_BOTS_RETRY_BASE_MS * attempt)
                        if (runtime.resolveAttachedSocket(hubEnv)?.socketId != hubSocket || isActiveReadyPoolHub(machineId) == null) {
                            return@launch
                        }
                    }
                    when (
                        val res = runtime.performCanonicalRpc(
                            hubEnv,
                            "list_bots",
                            params,
                            UUID.randomUUID().toString(),
                            timeoutMs = REMOTE_BOTS_TIMEOUT_MS,
                        )
                    ) {
                        is CoreValueResult.Failure -> {
                            lastError = res.message
                            GoatCoreLog.w(
                                "Remote Pool Hub list_bots failed hub=$machineId via=$hubEnv attempt=${attempt + 1}/${MAX_REMOTE_BOTS_RETRIES + 1}: ${res.message}",
                            )
                        }
                        is CoreValueResult.Success -> {
                            val root = runCatching { JSONObject(res.value) }.getOrNull()
                            val arr = root?.optJSONArray("bots") ?: root?.optJSONObject("value")?.optJSONArray("bots")
                            if (arr == null) {
                                lastError = "Could not read bots from $machineLabel."
                                GoatCoreLog.w(
                                    "Remote Pool Hub list_bots returned malformed payload hub=$machineId via=$hubEnv attempt=${attempt + 1}/${MAX_REMOTE_BOTS_RETRIES + 1}",
                                )
                            } else {
                                val parsed = buildList(arr.length()) {
                                    for (i in 0 until arr.length()) {
                                        val row = arr.optJSONObject(i) ?: continue
                                        if (!row.isNull("archivedAt")) continue
                                        val botId = row.string("botId") ?: continue
                                        runtime.frames.botRoster.parseProfile(row, botId)?.let(::add)
                                    }
                                }
                                remoteBotsLastFetchMs[machineId] = runtime.clockMs()
                                runtime.frames.botRoster.publishRemoteBots(machineId, hubSocket, machineLabel, parsed)
                                return@launch
                            }
                        }
                    }
                }
                runtime.frames.botRoster.failRemoteBots(machineId, hubSocket, machineLabel, lastError)
            } finally {
                runtime.frames.botRoster.markRemoteHubSyncing(machineId, syncing = false)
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
        if (runtime.isDirectlyConnected(id)) {
            return if (runtime.refreshCardsAndBotsInPlace(id)) {
                CoreActionResult.Accepted
            } else {
                reconnect(id)
            }
        }
        return reconnect(id)
    }

    internal fun resolveBotCreationTarget(preferredEnvironmentId: String?): BotCreationHubResolution {
        val ws = workspace.value
        val localNodeToEnv = runtime.frames.localNodeIdToEnvironmentIdSnapshot()
        val localNodeIdsByEnv = LinkedHashMap<String, MutableSet<String>>()
        for ((nodeId, envId) in localNodeToEnv) {
            localNodeIdsByEnv.getOrPut(envId) { LinkedHashSet() }.add(nodeId)
        }
        val candidates = LinkedHashMap<String, BotExecutionMachineCandidate>()
        for (host in ws.hosts) {
            val isDirect = paired(host.id)
            val localNodes = localNodeIdsByEnv.getOrPut(host.id) { LinkedHashSet() }
            localNodes.add(host.id)
            val nodeId = localNodes.lastOrNull { it != host.id } ?: host.id
            candidates[host.id] = BotExecutionMachineCandidate(
                environmentId = host.id,
                nodeId = nodeId,
                name = host.name,
                available = host.isOnline && !host.authExpired,
                isDirectPaired = isDirect,
                nodeIds = localNodes.toSet(),
            )
        }
        for (peer in runtime.frames.fleetState.allMachines()) {
            val mappedEnv = localNodeToEnv[peer.nodeId]
            if (mappedEnv != null && candidates.containsKey(mappedEnv)) continue
            if (candidates.containsKey(peer.nodeId)) continue
            candidates[peer.nodeId] = BotExecutionMachineCandidate(
                environmentId = peer.nodeId,
                nodeId = peer.nodeId,
                name = peer.name,
                available = peer.isOnline,
                isDirectPaired = false,
            )
        }
        val readings = LinkedHashMap<String, BotPoolOwnerReading>()
        for ((envId, status) in runtime.frames.fleetState.allHostStatuses()) {
            val owner = status.poolOwner
            val main = status.poolMain
            val isOwner = owner != null && runtime.frames.isLocalEnvironmentNode(envId, owner.nodeId)
            readings[envId] = when {
                owner == null && main == null -> BotPoolOwnerReading.Standalone
                owner == null || !owner.isReady -> BotPoolOwnerReading.Waiting
                isOwner -> if (main == null) BotPoolOwnerReading.Ready(owner.nodeId) else BotPoolOwnerReading.Waiting
                main == null || main.nodeId != owner.nodeId -> BotPoolOwnerReading.Waiting
                else -> BotPoolOwnerReading.Ready(owner.nodeId)
            }
        }
        val primary = preferredEnvironmentId?.trim()?.takeIf { it.isNotEmpty() }
            ?: selected.value
            ?: ws.hosts.firstOrNull { it.isActive }?.id
            ?: botRoster.value.environmentId
        return BotsHubTargetResolver.resolveHubCreation(
            preferredEnvironmentId = primary,
            machines = candidates.values.toList(),
            localNodeIdsByEnv = localNodeIdsByEnv,
            readings = readings,
        )
    }

    private data class RemoteBotCreationContext(
        val transportEnvId: String,
        val transportSocketId: String,
        val machineRef: JSONObject,
        val models: Map<String, BotCreationModel>,
        val mainModelJson: String?,
        val operateAllowed: Boolean,
        val permissionsKnown: Boolean,
    )

    private fun creationRefusal(block: BotCreateBlock): String = when (block) {
        BotCreateBlock.NOT_KNOWN -> "Syncing your bots and recent activity."
        BotCreateBlock.NO_PERMISSION -> "You don't have permission to add bots on this computer."
        BotCreateBlock.NO_MODEL -> "No bot model is available."
    }

    private fun resolveRemoteBotCreationContext(targetEnvId: String): RemoteBotCreationContext? {
        if (targetEnvId.isBlank() || paired(targetEnvId) || isActiveReadyPoolHub(targetEnvId) != null) return null
        val targetHost = workspace.value.hosts.firstOrNull { it.id == targetEnvId }
        val fleetPeer = runtime.frames.fleetState.relayHubForMachine(targetEnvId)
        val peerOnline = when {
            targetHost != null -> targetHost.isOnline && !targetHost.authExpired
            fleetPeer != null -> fleetPeer.isOnline
            else -> false
        }
        if (!peerOnline) return null
        val (transportEnv, machineRef) = runtime.resolveTransportAndMachine(targetEnvId)
        if (transportEnv.isNullOrBlank() || machineRef == null) return null
        val hubHost = workspace.value.hosts.firstOrNull { it.id == transportEnv }
        if (hubHost != null && (!hubHost.isOnline || hubHost.authExpired)) return null
        val attached = runtime.resolveAttachedSocket(transportEnv) ?: return null
        val hubState = machines.value[transportEnv]
        val operateAllowed = hubState != null && hubState.socket == attached.socketId && hubState.operate
        val remoteState = machines.value[targetEnvId]
        val models = LinkedHashMap<String, BotCreationModel>()
        remoteState?.models?.let { models.putAll(it) }
        if (models.isEmpty()) {
            for (m in runtime.frames.usageAndCatalog.availableModels(targetEnvId)) {
                val inst = m.providerInstanceId?.trim()?.takeIf { it.isNotEmpty() } ?: continue
                val key = JSONObject().put("instanceId", inst).put("model", m.id).toString()
                models[key] = BotCreationModel(key, "${m.label} · $inst")
            }
        }
        val mainModelJson = remoteState?.profiles?.values?.singleOrNull { it.entry.isMain }?.modelJson
            ?: models.values.firstOrNull()?.id
        return RemoteBotCreationContext(transportEnv, attached.socketId, machineRef, models, mainModelJson, operateAllowed, hubState?.permissionsKnown == true)
    }

    private fun resolveModelSelectionJson(
        requestedModelId: String?,
        models: Map<String, BotCreationModel>,
        fallbackMainModelJson: String?,
    ): String? {
        if (requestedModelId == null) return fallbackMainModelJson
        models[requestedModelId]?.id?.let { return it }
        val clean = requestedModelId.trim()
        return models.values.firstOrNull { entry ->
            runCatching { JSONObject(entry.id).optString("model") == clean }.getOrDefault(false)
        }?.id
    }

    override fun botCreationAvailability(id: String): BotCreationAvailability {
        val hub = resolveBotCreationTarget(id)
        if (hub.blockedMessage != null) {
            return BotCreationAvailability(
                canCreate = false,
                reason = hub.blockedMessage,
                targetEnvironmentId = null,
                selectableDirectEnvironmentIds = hub.selectableDirectEnvironmentIds,
                poolTarget = hub.target,
            )
        }
        val effectiveId = hub.resolvedEnvironmentId ?: id
        val directState = live(effectiveId)
        if (directState != null) {
            val block = directState.createBlock
            return BotCreationAvailability(
                canCreate = block == null,
                reason = block?.let(::creationRefusal),
                block = block,
                targetEnvironmentId = effectiveId,
                selectableDirectEnvironmentIds = hub.selectableDirectEnvironmentIds,
                poolTarget = hub.target,
            )
        }
        resolveRemoteBotCreationContext(effectiveId)?.let { remote ->
            val block = when {
                !remote.operateAllowed -> if (remote.permissionsKnown) BotCreateBlock.NO_PERMISSION else BotCreateBlock.NOT_KNOWN
                remote.models.isEmpty() && remote.mainModelJson == null -> BotCreateBlock.NO_MODEL
                else -> null
            }
            return BotCreationAvailability(
                canCreate = block == null,
                reason = block?.let(::creationRefusal),
                block = block,
                targetEnvironmentId = effectiveId,
                selectableDirectEnvironmentIds = hub.selectableDirectEnvironmentIds,
                poolTarget = hub.target,
            )
        }
        if (isActiveReadyPoolHub(effectiveId) != null) {
            return BotCreationAvailability(
                canCreate = false,
                reason = "Pair this computer directly or use desktop to add bots.",
                targetEnvironmentId = null,
                selectableDirectEnvironmentIds = hub.selectableDirectEnvironmentIds,
                poolTarget = hub.target,
            )
        }
        return BotCreationAvailability(
            canCreate = false,
            reason = "Connect this computer and sync its bots first.",
            targetEnvironmentId = effectiveId,
            selectableDirectEnvironmentIds = hub.selectableDirectEnvironmentIds,
            poolTarget = hub.target,
        )
    }

    override fun botCreationCapabilities(environmentId: String): BotCreationCapabilities {
        val hub = resolveBotCreationTarget(environmentId)
        if (hub.blockedMessage != null) return BotCreationCapabilities()
        val effectiveId = hub.resolvedEnvironmentId ?: environmentId
        live(effectiveId)?.takeIf(::writable)?.let { state ->
            return BotCreationCapabilities(models = state.models.isNotEmpty(), accent = true, generateAvatar = true, uploadAvatar = true)
        }
        val remote = resolveRemoteBotCreationContext(effectiveId)
            ?.takeIf { it.operateAllowed && (it.models.isNotEmpty() || it.mainModelJson != null) }
            ?: return BotCreationCapabilities()
        return BotCreationCapabilities(models = remote.models.isNotEmpty(), accent = true, generateAvatar = false, uploadAvatar = false)
    }

    override fun botCreationModels(environmentId: String): List<BotCreationModel> {
        val hub = resolveBotCreationTarget(environmentId)
        if (hub.blockedMessage != null) return emptyList()
        val effectiveId = hub.resolvedEnvironmentId ?: environmentId
        live(effectiveId)?.let { return it.models.values.toList() }
        return resolveRemoteBotCreationContext(effectiveId)?.models?.values?.toList().orEmpty()
    }

    override suspend fun createBot(environmentId: String, name: String, purpose: String, avatar: String, requestId: String) =
        createBotWithProfile(environmentId, BotCreationProfile(name, purpose, avatar), requestId)

    override suspend fun createBotWithProfile(environmentId: String, profile: BotCreationProfile, requestId: String): CoreValueResult<BotCreationResult> {
        val hub = resolveBotCreationTarget(environmentId)
        if (hub.blockedMessage != null) {
            return CoreValueResult.Failure(hub.blockedMessage, isUnavailable = true)
        }
        val targetEnvId = hub.resolvedEnvironmentId ?: environmentId
        val remoteCtx = if (!paired(targetEnvId)) resolveRemoteBotCreationContext(targetEnvId) else null
        if (!paired(targetEnvId) && remoteCtx == null) {
            return CoreValueResult.Failure(
                "Pair this computer directly or use desktop to add bots.",
                isUnavailable = true,
            )
        }
        val directState = if (remoteCtx == null) {
            live(targetEnvId)?.takeIf(::writable)
                ?: return CoreValueResult.Failure("This computer is unavailable for bot creation.", true)
        } else null
        if (remoteCtx != null && !remoteCtx.operateAllowed) {
            return CoreValueResult.Failure("You don't have permission to add bots on this computer.", isUnavailable = true)
        }
        val selection = if (directState != null) {
            resolveModelSelectionJson(
                profile.modelId,
                directState.models,
                directState.profiles.values.singleOrNull { it.entry.isMain }?.modelJson,
            )
        } else {
            resolveModelSelectionJson(profile.modelId, remoteCtx!!.models, remoteCtx.mainModelJson)
        }
        if (selection == null) return CoreValueResult.Failure("Choose an available bot model.")
        if (requestId.isBlank() || profile.name.isBlank() ||
            (profile.color != null && !HEX_COLOR_REGEX.matches(profile.color)) ||
            (profile.avatarImageUrl != null && !avatarPath.matches(profile.avatarImageUrl)) ||
            (profile.avatarCrop != null && (profile.avatarImageUrl == null || profile.avatarCrop !in setOf("circle", "rounded", "square")))
        ) return CoreValueResult.Failure("Invalid bot profile.")
        val face = JSONObject().apply {
            put("shape", profile.avatar.trim().ifEmpty { "circle" })
            put("color", profile.color ?: BOT_NEUTRAL_COLOR)
            put("goat", profile.avatar == "goat")
            put("imageUrl", profile.avatarImageUrl)
            put("imageCrop", profile.avatarCrop)
        }
        val params = JSONObject().put("name", profile.name.trim()).put("purpose", profile.purpose)
            .put("face", face).put("modelSelection", JSONObject(selection))
            .apply { remoteCtx?.machineRef?.let { put("machine", it) } }
        val dispatchEnv = remoteCtx?.transportEnvId ?: targetEnvId
        val expectedSocket = remoteCtx?.transportSocketId ?: directState!!.socket
        val response = runtime.performCanonicalRpc(dispatchEnv, "create_bot", params, requestId)
        if (response is CoreValueResult.Failure) return response
        val result = runCatching { JSONObject((response as CoreValueResult.Success).value) }.getOrNull()
        val bot = result?.optJSONObject("bot")
        val key = bot?.string("botId") ?: result?.string("botId")
        val thread = bot?.string("sessionThreadId") ?: result?.string("threadId")
        val socketStillValid = if (remoteCtx != null) {
            runtime.resolveAttachedSocket(dispatchEnv)?.socketId == expectedSocket
        } else {
            live(targetEnvId)?.socket == expectedSocket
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
        val directState = checkNotNull(live(environmentId)?.takeIf(::writable)) { "Computer unavailable." }
        val expectedSocket = directState.socket
        val body = JSONObject().put("prompt", prompt.trim()).put("aspectRatio", "1:1")
        val item = post(environmentId, "/api/media-gen/generate-image", "application/json", body.toString().toByteArray())
            .string("libraryItemId")
        val socketValid = live(environmentId)?.socket == expectedSocket
        check(item != null && socketValid) { "Could not generate a bot avatar." }
        val adopt = JSONObject().put("libraryItemId", item).toString().toByteArray()
        return post(environmentId, "/api/bots/avatars/from-media", "application/json", adopt).avatar()
    }

    private suspend fun post(id: String, path: String, type: String, bytes: ByteArray): JSONObject {
        val directState = checkNotNull(live(id)?.takeIf(::writable)) { "Bot creation unavailable." }
        val (status, response) = http.post(id, path, type, bytes, directState.socket)
        check(status in 200..299) { "Avatar request failed." }
        return runCatching { JSONObject(response) }.getOrNull() ?: error("Invalid avatar response.")
    }

    private fun JSONObject.avatar() = string("avatarPath")?.takeIf(avatarPath::matches) ?: error("Invalid bot avatar.")

    private companion object {
        const val REMOTE_BOTS_COOLDOWN_MS: Long = 15_000L
        const val REMOTE_BOTS_TIMEOUT_MS: Long = 15_000L
        const val REMOTE_BOTS_RETRY_BASE_MS: Long = 1_500L
        const val MAX_REMOTE_BOTS_RETRIES: Int = 2
        const val MAX_CONCURRENT_REMOTE_BOT_HYDRATIONS: Int = 3
        val HEX_COLOR_REGEX = Regex("#[0-9a-fA-F]{6}")
    }
}
