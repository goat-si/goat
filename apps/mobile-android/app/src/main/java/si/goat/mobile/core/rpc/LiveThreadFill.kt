package si.goat.mobile.core.rpc

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.drop
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import org.json.JSONObject
import si.goat.mobile.core.ffi.DirectThreadListUniFfi
import si.goat.mobile.core.ffi.RustFillGroup
import si.goat.mobile.core.ffi.RustFillGroupId
import si.goat.mobile.core.ffi.RustFillRead
import si.goat.mobile.core.ffi.RustFilledGroup
import si.goat.mobile.core.ffi.RustMainGroupKind
import si.goat.mobile.core.ffi.ThreadListFfi
import si.goat.mobile.core.models.GoatCoreLog
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.features.threads.list.MainGroup
import si.goat.mobile.features.threads.list.MainListFill
import si.goat.mobile.features.threads.list.ThreadListSettingsStore

/**
 * Reads the rest of the main list in the background, once a computer's first answer is on screen. That answer holds only active threads and
 * counts the others in groups. The shared core decides which group comes next and when to stop.
 *
 * Threads the phone had before a new connection stay on screen until their group was read to its end.
 */
internal class LiveThreadFill(private val rt: LiveGoatCoreClientRuntime, rules: ThreadListFfi = DirectThreadListUniFfi) {
    private class Kept(val machineId: String, val groupKey: String)

    private val lock = Any()
    private val planner = rules.fillPlanner()

    /** The connection whose first answer is on screen, by computer. */
    private val shown = HashMap<String, String>()
    private var groups = emptyList<MainGroup>()
    private var reports = MainListFill()
    private var reported = emptySet<String>()

    /** Threads the answers left out, by computer and thread. Nobody knows yet whether they still exist. */
    private val kept = HashMap<String, HashMap<String, Kept>>()

    /** The pages that are on their way. One that is not here any more was asked for before a reset or on an old connection. */
    private val asked = HashMap<Long, RustFillGroupId>()

    /**
     * Threads that a computer removed while a page was on its way, by computer and thread. Its page can still name them. The word of the
     * machine a thread runs on counts for the pages of every computer, and stands under [EVERYWHERE].
     */
    private val removed = HashSet<Pair<String, String>>()

    /** Every thread removed since the start and not sent again. The saved list must not bring one back that never came. */
    private var gone = emptySet<String>()

    /** What the groups that were read to their end hold. */
    private val filled = HashMap<RustFillGroupId, Set<String>>()

    /** The groups that are only counted, of the machines that could not name all of theirs. */
    private var counted = emptyMap<String, Set<String>>()

    private val _state = MutableStateFlow(MainListFill())
    val state: StateFlow<MainListFill> = _state

    private val held get() = rt.frames.groupsAndJobs

    /** Bot threads are read only while the list shows them. */
    fun followSettings() {
        rt.scope.launch { ThreadListSettingsStore.settings.map { it.showGoatBotThreads }.distinctUntilChanged().drop(1).collect { refresh() } }
    }

    /** The first answer of this connection is on screen. */
    fun start(environmentId: String) {
        val socketId = rt.attachedSockets[environmentId]?.socketId ?: return
        synchronized(lock) { if (shown.put(environmentId, socketId) != socketId) restart(environmentId) }
        refresh()
    }

    /** The connection is gone. What was read of it stays on screen, and the next connection reads it again. */
    fun stop(environmentId: String) {
        synchronized(lock) {
            if (shown.remove(environmentId) == null) return
            restart(environmentId)
        }
        refresh()
    }

    fun forget(environmentId: String) {
        synchronized(lock) { kept.remove(environmentId) }
        stop(environmentId)
    }

    /** The computer drops the cards of one machine, or all of them. Pages from before are void. [refresh] reads the groups again. */
    fun reset(environmentId: String, nodeId: String?) {
        synchronized(lock) { restart(environmentId, nodeId) }
    }

    private fun restart(environmentId: String, nodeId: String? = null) {
        fun isMeant(id: RustFillGroupId) = id.hostId == environmentId && (nodeId == null || id.nodeId == nodeId)
        if (nodeId == null) planner.restartHost(environmentId) else planner.restartMachine(environmentId, nodeId)
        asked.values.removeAll(::isMeant)
        if (asked.isEmpty()) removed.clear()
        filled.keys.removeAll(::isMeant)
    }

    fun loadMore(only: List<RustFillGroupId>) = change { planner.loadMore(only) }
    fun retry() = change { planner.retry() }

    /** Takes the groups as the computers count them now. */
    fun refresh() {
        val nodes = rt.frames.localNodeIdToEnvironmentIdSnapshot()
        val withBots = ThreadListSettingsStore.settings.value.showGoatBotThreads
        val hosts = held.mainGroups()
        val gone = synchronized(lock) {
            val found = ArrayList<MainGroup>()
            val complete = HashSet<String>()
            val topLevel = HashSet<String>()
            val named = HashSet<String>()
            val onlyCounted = HashMap<String, Set<String>>()
            // A machine's own report goes before what another computer says of it, and one that can be asked before one that cannot.
            for (isAway in listOf(false, true)) for (isLinked in listOf(false, true)) for (host in hosts) {
                if (host.isAway != isAway) continue
                val canAsk = !isAway && shown[host.environmentId].let { it != null && it == rt.attachedSockets[host.environmentId]?.socketId }
                for (machine in host.machines) {
                    if ((machine.nodeId != null) != isLinked) continue
                    val machineId = LiveGoatCoreClientProjections.canonicalizeMachineNodeId(machine.nodeId, nodes) ?: host.environmentId
                    if (named.add(machineId)) {
                        if (machine.hasEveryGroup) complete += machineId
                        if (machine.hasAllTopLevel) topLevel += machineId
                        if (!machine.hasEveryGroup) onlyCounted[machineId] = host.countedGroups(machine.nodeId)
                    }
                    for (group in machine.groups) {
                        if (group.kind == RustMainGroupKind.BOT && !withBots) continue
                        val id = RustFillGroupId(host.environmentId, machine.nodeId, group.groupKey)
                        found += MainGroup(id, machineId, group.kind, group.projectId, group.counts, group.latestActivityMs, machine.isStale || !canAsk)
                    }
                }
            }
            groups = found
            reported = named
            counted = onlyCounted
            val hasEveryRow = complete.containsAll(reported) && rt.allHostsProvider().all { it.environmentId in reported || sendsWholeList(it.environmentId) } &&
                rt.frames.fleetState.allMachines().none { it.isOnline && !it.isLocalHub && isUnreported(it, reported, nodes) }
            planner.setGroups(
                found.map { RustFillGroup(it.id, it.machineId, it.counts.total, it.latestActivityMs, it.kind == RustMainGroupKind.OWNER_MISSING, it.isStale) },
                hasEveryRow,
            )
            val unknown = named - complete + rt.allHostsProvider().map { it.environmentId }.filter { it !in named && !sendsWholeList(it) } +
                rt.frames.fleetState.allMachines().filter { !it.isLocalHub && isUnreported(it, named, nodes) }
                    .flatMap { listOf(it.nodeId, it.penNodeId) }.filter { it.isNotBlank() }.map { LiveGoatCoreClientProjections.canonicalizeMachineNodeId(it, nodes) ?: it }
            reports = MainListFill(isActive = reported.isNotEmpty(), completeMachineIds = complete, topLevelMachineIds = topLevel, unknownMachineIds = unknown, goneThreadIds = gone)
            kept.flatMap { (environmentId, threads) ->
                // A machine that starts over names its groups in a moment.
                val left = threads.filter { (_, thread) -> thread.machineId in reported && !mayHold(environmentId, thread.machineId, thread.groupKey) }.keys.toList()
                threads.keys.removeAll(left)
                left.map { environmentId to it }
            }.groupBy({ it.first }, { it.second }).mapValues { (environmentId, threads) -> drop(environmentId, threads) }
        }
        for ((environmentId, threads) in gone) rt.frames.forgetSavedCards(environmentId, threads)
        change {}
    }

    private fun sendsWholeList(environmentId: String) = rt.firstCards.hasHello(environmentId) && !rt.firstCards.sendsOnlyActive(environmentId)

    /** A computer that sends whole lists counts no groups, for the machines linked to it neither. */
    private fun isUnreported(machine: FleetPeerMachineRecord, reported: Set<String>, nodes: Map<String, String>): Boolean {
        if (!rt.firstCards.sendsOnlyActive(machine.hubEnvironmentId)) return false
        return listOf(machine.nodeId, machine.penNodeId).filter { it.isNotBlank() }
            .none { node -> (LiveGoatCoreClientProjections.canonicalizeMachineNodeId(node, nodes) ?: node).let { it in reported || rt.attachedSockets.containsKey(it) } }
    }

    /** Whether a thread of this group can still be in the list of this computer. A group that is not named may only be cut off. */
    private fun mayHold(environmentId: String, machineId: String, groupKey: String): Boolean {
        if (groups.any { it.id.hostId == environmentId && it.machineId == machineId && it.id.groupKey == groupKey }) return true
        if (machineId !in reported) return false
        if (groupKey == "other" || groupKey.startsWith("project:")) return machineId !in reports.topLevelMachineIds
        // Threads under a coordinator have rows only when it is gone, and the row that says so may be among those cut off.
        return groupKey.startsWith("thread:") && counted[machineId]?.contains(groupKey) == false
    }

    private inline fun change(act: () -> Unit) {
        val reads = synchronized(lock) {
            act()
            val reads = planner.nextReads().onEach { asked[it.token] = it.id }
            val states = planner.groupStates()
            _state.value = reports.copy(status = planner.status(), groups = groups.mapNotNull { group -> states[group.id]?.let { group.copy(state = it) } })
            reads
        }
        reads.forEach(::start)
    }

    private fun start(read: RustFillRead) {
        rt.scope.launch {
            try {
                read(read)
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (error: Exception) {
                // Nobody else catches what this throws. The group shows that it could not be read, and can be tried again.
                GoatCoreLog.w("Reading a page of threads failed: ${error.javaClass.simpleName}")
                synchronized(lock) { take(read.token) }
                change { planner.failRead(read.token) }
            }
        }
    }

    private suspend fun read(read: RustFillRead) {
        val environmentId = read.id.hostId
        val answer = withTimeoutOrNull(PAGE_TIMEOUT_MS) {
            held.ask(environmentId, JSONObject(read.pageJson)) { subId ->
                rt.sendFireAndForgetFrame(environmentId, JSONObject().put("type", "unsubscribe").put("subId", subId))
            }
        }
        val page = (answer as? CoreValueResult.Success)?.value
        if (page?.page == null) {
            if (synchronized(lock) { take(read.token) }) change { planner.failRead(read.token) }
            return
        }
        val nodes = rt.frames.localNodeIdToEnvironmentIdSnapshot()
        val cards = page.cards.associateBy { card ->
            val node = card.optJSONObject("machine")?.optNonNullString("nodeId").orEmpty().trim().ifEmpty { null }
            val owner = LiveGoatCoreClientProjections.canonicalizeMachineNodeId(node, nodes) ?: environmentId
            HostScopedThreadId.format(owner, card.optNonNullString("id").trim())
        }
        // In one step, so that a reset or a removed thread comes before the page or after it.
        synchronized(lock) {
            val left = removed.filter { it.first == environmentId || it.first == EVERYWHERE }.mapTo(HashSet()) { it.second }
            if (!take(read.token)) return
            kept.values.forEach { it.keys.removeAll(cards.keys) }
            val known = rt.frames.cardsStore.heldCards(environmentId)
            // A page of a linked machine can be older than what the computer sent since.
            val news = cards.filter { (id, card) -> id !in left && hasRow(card) && (known[id]?.cardSequence ?: 0L) <= card.optLong("appliedSeq", 0L) }
            rt.frames.cardsStore.upsertCards(environmentId, news.values.toList())
        }
        val oldest = page.cards.mapNotNull { LiveGoatCoreClientProjections.parseRfc3339Ms(it.optNonNullString("updatedAt")) }.minOrNull()
        var whole: RustFilledGroup? = null
        change {
            whole = planner.finishRead(read.token, cards.keys.toList(), page.page.optNullableString("before"), oldest)
                ?.also { filled[it.id] = it.threadIds.toHashSet() }
        }
        whole?.let { dropMissing(it.id) }
    }

    /** False for a page that was asked for before a reset or on an old connection. */
    private fun take(token: Long): Boolean = (asked.remove(token) != null).also { if (asked.isEmpty()) removed.clear() }

    /** A computer says that this thread is gone. */
    fun noteRemoved(environmentId: String, threadId: String) {
        val owner = HostScopedThreadId.parse(threadId, environmentId).environmentId
        synchronized(lock) {
            if (asked.isNotEmpty()) removed += (if (owner == environmentId) EVERYWHERE else environmentId) to threadId
            // A linked computer can be behind the machine itself.
            if (owner != environmentId && rt.attachedSockets.containsKey(owner)) return
            publishGone(gone + threadId)
        }
    }

    /**
     * What a group no longer holds is gone, unless a computer has sent it since. A thread that changed while the pages were read is on none of
     * them, and its card can come a moment after the last one. A machine that is paired and also linked is read once, for both.
     */
    private fun dropMissing(id: RustFillGroupId) {
        val missing = synchronized(lock) {
            val machineId = groups.firstOrNull { it.id == id }?.machineId ?: return
            val held = filled[id] ?: return
            kept.flatMap { (environmentId, threads) ->
                threads.filter { (thread, kept) -> thread !in held && kept.machineId == machineId && kept.groupKey == id.groupKey }.map { Triple(environmentId, it.key, it.value) }
            }
        }
        if (missing.isEmpty()) return
        rt.scope.launch {
            delay(LATE_CHANGE_MS)
            val gone = synchronized(lock) {
                if (id !in filled) return@launch
                missing.filter { (environmentId, thread, was) -> kept[environmentId]?.let { it[thread] === was && it.remove(thread) != null } == true }
                    .groupBy({ it.first }, { it.second }).mapValues { (environmentId, threads) -> drop(environmentId, threads) }
            }
            for ((environmentId, threads) in gone) rt.frames.forgetSavedCards(environmentId, threads)
        }
    }

    /** Under the lock, so that a card a computer sends now comes back after it. Returns what left the list. */
    private fun drop(environmentId: String, threads: List<String>): List<HostScopedThreadId> = threads.map { HostScopedThreadId.parse(it, environmentId) }
        .filter { rt.activeThreadIdsByEnv[it.environmentId] != it.threadId && it.compositeId !in rt.threadScreens.ids.value }
        .also { rt.frames.removeCards(environmentId, it) }

    /**
     * Keeps those of [threads], which the whole answer of a computer left out, whose group will be read. They neither run nor need the person,
     * because the answer names every thread that does. Returns the ones it keeps.
     */
    fun keep(environmentId: String, threads: Map<String, ThreadListItemMetadata>): Set<String> {
        refresh()
        val keep = synchronized(lock) {
            threads.filter { (_, thread) -> mayHold(environmentId, thread.environmentId, thread.groupKey) }
                .onEach { (id, thread) -> kept.getOrPut(environmentId) { HashMap() }[id] = Kept(thread.environmentId, thread.groupKey) }.keys
        }
        // Another computer may have read the group already.
        for (id in synchronized(lock) { filled.keys.filter { it.hostId != environmentId } }) dropMissing(id)
        if (keep.isNotEmpty()) rt.frames.cardsStore.changeLocally(
            keep, { it.atRest() },
        ) { it.copy(status = it.status.idle(), hasActiveRun = false, isBusyOnHost = false, isWorkingShelfCandidate = false, workingDurationLabel = null) }
        return keep
    }

    /** Some rows wait for word whether their threads still exist. */
    val checksRows: Boolean get() = synchronized(lock) { removed.isNotEmpty() || gone.isNotEmpty() || kept.values.any { it.isNotEmpty() } }

    /** A computer sent these threads, so they exist, also for another computer that shows a copy. */
    fun noteSent(environmentId: String, threads: Collection<String>) {
        synchronized(lock) {
            val sent = threads.toSet()
            removed.removeAll { (source, id) -> id in sent && (source == environmentId || HostScopedThreadId.parse(id, environmentId).environmentId == environmentId) }
            kept.values.forEach { it.keys.removeAll(sent) }
            if (gone.any { it in sent }) publishGone(gone - sent)
        }
    }

    private fun publishGone(threads: Set<String>) {
        gone = threads
        reports = reports.copy(goneThreadIds = threads)
        _state.value = _state.value.copy(goneThreadIds = threads)
    }

    private companion object {
        const val EVERYWHERE = ""
        const val PAGE_TIMEOUT_MS = 20_000L

        /** A computer sends changed cards at most this much later. */
        const val LATE_CHANGE_MS = 1_000L

        /** Subagents, side chats and delegated tasks have no row, also when their launcher is gone. */
        fun hasRow(card: JSONObject): Boolean {
            val launched = card.optJSONObject("launchedBy")
            return card.optNonNullString("kind") != "subagent" && card.isNull("sideChatOf") &&
                !(launched?.optNonNullString("via") == "delegate_task" && launched.isNull("environmentId"))
        }
    }
}

private fun ThreadListStatus.idle() = if (this == ThreadListStatus.FAILED || this == ThreadListStatus.LIMITED) this else ThreadListStatus.READY

/** A thread that its computer did not name among the active ones. */
internal fun ThreadSummary.atRest() =
    copy(isRunning = false, needsAttention = false, activeRunStartedAtMs = null, workingDurationLabel = null, threadStatus = threadStatus?.idle())
