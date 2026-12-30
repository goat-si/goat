package si.goat.mobile.core.rpc

import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.channels.BufferOverflow
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import org.json.JSONObject
import si.goat.mobile.core.ffi.DirectThreadGroupsUniFfi
import si.goat.mobile.core.ffi.RustGroupCounts
import si.goat.mobile.core.ffi.RustJobThreadPlace
import si.goat.mobile.core.ffi.RustMainGroupKind
import si.goat.mobile.core.ffi.RustMainGroups
import si.goat.mobile.core.ffi.RustThreadGroup
import si.goat.mobile.core.ffi.ThreadGroupsFfi
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.launched.ChangedJobs
import si.goat.mobile.features.threads.launched.CoordinatorCounts
import si.goat.mobile.features.threads.launched.CountedGroup
import si.goat.mobile.features.threads.launched.ExternalJobItem
import si.goat.mobile.features.threads.launched.ExternalJobLists
import si.goat.mobile.features.threads.launched.ExternalJobRef
import si.goat.mobile.features.threads.launched.PastJobs

/**
 * The group counts and external jobs of every paired computer, and the pages that open sheets wait for. The rules live in the shared core.
 * Nothing here is saved.
 */
internal class LiveGroupsAndJobs(
    private val localNodeIds: () -> Map<String, String>,
    private val send: (environmentId: String, frame: JSONObject) -> Boolean,
    private val rules: ThreadGroupsFfi = DirectThreadGroupsUniFfi,
) {

    /** The answer to one page: its cards, and the entry of the `card_page` that ends it. */
    class SheetAnswer(val cards: List<JSONObject>, val page: JSONObject?)

    private class Host(rules: ThreadGroupsFfi) {
        val groups = rules.threadGroups()
        val jobs = rules.externalJobs()

        /** Null is the computer itself. The core answers for one machine at a time. */
        val nodeIds: MutableSet<String?> = java.util.Collections.synchronizedSet(LinkedHashSet())

        @Volatile var jobsSocketId: String? = null

        /** The first answer of a connection does not say what changed before it. */
        @Volatile var isFirstJobsAnswer = false

        /** Its counts are from before it went away. */
        @Volatile var isAway = false
    }

    /** The groups of the main list that one paired computer named, by machine. */
    class HostGroups(
        val environmentId: String, val isAway: Boolean, val machines: List<RustMainGroups>,
        /** The groups of the threads a coordinator started, on one machine. */
        val countedGroups: (nodeId: String?) -> Set<String>,
    )

    private class Wait(val environmentId: String, val answer: CompletableDeferred<CoreValueResult<SheetAnswer>>) { val cards = ArrayList<JSONObject>() }

    private val hosts = ConcurrentHashMap<String, Host>()
    private val waits = ConcurrentHashMap<String, Wait>()
    private val nextId = AtomicLong(1L)
    /** After the counts of a computer changed, with no lock held. */
    @Volatile var onGroupsChanged: () -> Unit = {}
    private val sheetPrefix = rules.sheetPageSubId("")

    private val _groupCounts = MutableStateFlow<Map<String, CoordinatorCounts>>(emptyMap())
    val groupCounts: StateFlow<Map<String, CoordinatorCounts>> = _groupCounts
    private val _unreadProjects = MutableStateFlow<List<CountedGroup>>(emptyList())
    val unreadProjects: StateFlow<List<CountedGroup>> = _unreadProjects
    private val _jobs = MutableStateFlow(ExternalJobLists())
    val jobs: StateFlow<ExternalJobLists> = _jobs
    private val _changedJobs = MutableSharedFlow<ChangedJobs>(extraBufferCapacity = 64, onBufferOverflow = BufferOverflow.DROP_OLDEST)
    val changedJobs: SharedFlow<ChangedJobs> = _changedJobs

    private fun host(environmentId: String) = hosts.getOrPut(environmentId) { Host(rules) }

    /** True when the frame belongs here alone. The answers of a sheet never reach the thread list. */
    fun take(environmentId: String, socketId: String, type: String, root: JSONObject, rawJson: String): Boolean {
        val subId = root.optNonNullString("subId")
        if (subId.startsWith(sheetPrefix)) {
            takeSheetFrame(subId, type, root)
            return true
        }
        when (type) {
            "group_rollups" -> {
                val host = host(environmentId)
                host.nodeIds += root.optNullableString("nodeId")
                val wasAway = host.isAway
                host.isAway = false
                if (host.groups.applyFrameJson(rawJson) || wasAway) refreshGroups()
                return true
            }
            "external_jobs" -> {
                val host = host(environmentId)
                val changed = host.jobs.applyFrameJson(rawJson) ?: return true
                refreshJobs()
                val isFirst = host.isFirstJobsAnswer
                host.isFirstJobsAnswer = false
                if (isFirst || changed.isNotEmpty()) _changedJobs.tryEmit(ChangedJobs(environmentId, if (isFirst) null else changed.toSet()))
                return true
            }
            "host_status" -> if (root.isNull("machine")) noteJobSupport(environmentId, socketId, root.optBoolean("externalJobs"))
            "cards_reset" -> {
                val groups = hosts[environmentId]?.groups ?: return false
                val node = root.optJSONObject("machine")?.optNullableString("nodeId")
                if (node == null) groups.clear() else groups.clearMachine(node)
                refreshGroups()
            }
        }
        return false
    }

    /** Asks for jobs once on every connection, and only a computer that has them. */
    private fun noteJobSupport(environmentId: String, socketId: String, isSupported: Boolean) {
        if (!isSupported && hosts[environmentId]?.jobs?.isSupported() != true) return
        val host = host(environmentId)
        host.jobs.setSupported(isSupported)
        if (!isSupported) {
            host.jobsSocketId = null
            refreshJobs()
        } else if (host.jobsSocketId != socketId) {
            val frame = JSONObject().put("type", "subscribe_external_jobs").put("subId", "external-jobs-${nextId.getAndIncrement()}")
            host.isFirstJobsAnswer = true
            host.jobsSocketId = socketId.takeIf { send(environmentId, frame) }
        }
    }

    /** Every computer has its own thread for frames. One result after the other, so an older one never replaces a newer one. */
    private fun refreshJobs() = synchronized(_jobs) {
        val sorted = hosts.entries.sortedBy { it.key }
        _jobs.value = ExternalJobLists(
            active = sorted.flatMap { (id, host) -> host.jobs.active().map { ExternalJobItem(id, it) } },
            past = sorted.map { (id, host) -> PastJobs(id, host.jobs.pastTotal()) }.filter { it.count > 0L },
        ) { job, isQuiet, isPinned -> hosts[job.environmentId]?.jobs?.place(job.jobId, isQuiet, isPinned) ?: RustJobThreadPlace.OWN_ROW }
    }

    private fun refreshGroups() {
        countCoordinators()
        findUnreadProjects()
        onGroupsChanged()
    }

    fun mainGroups(): List<HostGroups> =
        hosts.entries.sortedBy { it.key }.map { (id, host) -> 
            HostGroups(id, host.isAway, host.groups.mainGroups()) { node -> host.groups.threadGroups(node).mapTo(HashSet()) { it.groupKey } }
        }.filter { it.machines.isNotEmpty() }

    /**
     * A machine that is paired itself and also linked to another computer reports its groups twice. Its own report is used, or the other one
     * while it is away itself.
     */
    private fun countCoordinators() = synchronized(_groupCounts) {
        val nodes = localNodeIds()
        val seen = HashSet<Pair<String, String>>()
        val found = LinkedHashMap<String, ArrayList<CountedGroup>>()
        val sorted = hosts.entries.sortedBy { it.key }
        for (isAway in listOf(false, true)) for (isLinked in listOf(false, true)) for ((environmentId, host) in sorted) {
            if (host.isAway != isAway) continue
            fun named(nodeId: String?) = LiveGoatCoreClientProjections.canonicalizeMachineNodeId(nodeId, nodes) ?: environmentId
            for (nodeId in synchronized(host.nodeIds) { host.nodeIds.filter { (it != null) == isLinked } }) for (group in host.groups.threadGroups(nodeId)) {
                val machineId = named(group.nodeId)
                if (!seen.add(machineId to group.groupKey)) continue
                val ownerId = HostScopedThreadId.format(named(group.ownerNodeId ?: group.nodeId), group.ownerThreadId)
                found.getOrPut(ownerId) { ArrayList(1) } += CountedGroup(environmentId, machineId, group)
            }
        }
        _groupCounts.value = found.mapValues { (_, groups) ->
            val sum = groups.map { it.group.counts }
                .reduce { a, b -> RustGroupCounts(a.total + b.total, a.running + b.running, a.needsYou + b.needsYou, a.unread + b.unread) }
            CoordinatorCounts(sum, groups)
        }
    }

    /** The groups of top-level threads with unread ones, each machine's own report before the one of a computer it is linked to. */
    private fun findUnreadProjects() = synchronized(_unreadProjects) {
        val nodes = localNodeIds()
        val found = hosts.entries.sortedBy { it.key }.filter { !it.value.isAway }.flatMap { (environmentId, host) ->
            host.groups.mainGroups().flatMap machine@{ machine ->
                val epoch = machine.epoch?.takeUnless { machine.isStale } ?: return@machine emptyList()
                val machineId = LiveGoatCoreClientProjections.canonicalizeMachineNodeId(machine.nodeId, nodes) ?: environmentId
                machine.groups.filter { (it.kind == RustMainGroupKind.PROJECT || it.kind == RustMainGroupKind.OTHER) && it.counts.unread > 0L }
                    .map { CountedGroup(environmentId, machineId, RustThreadGroup(machine.nodeId, it.groupKey, "", null, it.counts, epoch, it.latestSeq, false)) }
            }
        }
        _unreadProjects.value = found.sortedBy { it.group.nodeId != null }.distinctBy { it.machineId to it.group.groupKey }
    }

    fun groupsOf(ownerId: String): List<CountedGroup> = _groupCounts.value[ownerId]?.groups.orEmpty()

    /** Sends one page request of a sheet and waits for its answer. [cancel] ends a request nobody waits for any more. */
    suspend fun ask(environmentId: String, page: JSONObject, cancel: (subId: String) -> Unit): CoreValueResult<SheetAnswer> {
        val subId = rules.sheetPageSubId(nextId.getAndIncrement().toString())
        val wait = Wait(environmentId, CompletableDeferred())
        waits[subId] = wait
        val frame = JSONObject().put("type", "subscribe_cards").put("subId", subId).put("after", JSONObject.NULL).put("includeRemote", true).put("projectPage", page)
        try {
            if (!send(environmentId, frame)) return CoreValueResult.Failure("Host is not connected.", isUnavailable = true)
            return wait.answer.await()
        } finally {
            if (waits.remove(subId) != null) cancel(subId)
        }
    }

    /** The cards come first, then one `card_page` with the cursor. */
    private fun takeSheetFrame(subId: String, type: String, root: JSONObject) {
        val wait = waits[subId] ?: return
        when (type) {
            "card_changed" -> root.optJSONObject("card")?.let(wait.cards::add)
            "cards_changed" -> root.optJSONArray("cards")?.let { wait.cards += collectJsonObjects(it) }
            "card_page" -> finish(subId, CoreValueResult.Success(SheetAnswer(wait.cards, root.optJSONArray("pages")?.optJSONObject(0))))
            "error" -> finish(subId, CoreValueResult.Failure(root.optString("message"), errorCode = root.optNullableString("code")))
        }
    }

    private fun finish(subId: String, answer: CoreValueResult<SheetAnswer>) { waits.remove(subId)?.answer?.complete(answer) }

    /** The last counts and jobs stay on screen until the computer sends them again. */
    fun disconnect(environmentId: String) {
        hosts[environmentId]?.let { host ->
            host.jobsSocketId = null
            host.isAway = true
            refreshGroups()
            host.jobs.disconnected()
            // Until the jobs come again it is not certain which ones ended, so their threads get rows.
            if (host.jobs.isSupported()) refreshJobs()
        }
        waits.filterValues { it.environmentId == environmentId }.keys
            .forEach { finish(it, CoreValueResult.Failure("Host is not connected.", isUnavailable = true)) }
    }

    fun clearEnvironment(environmentId: String) {
        disconnect(environmentId)
        if (hosts.remove(environmentId) == null) return
        refreshGroups()
        refreshJobs()
    }
}
