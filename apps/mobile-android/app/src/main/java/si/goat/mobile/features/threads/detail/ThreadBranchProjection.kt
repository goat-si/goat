package si.goat.mobile.features.threads.detail

import si.goat.mobile.features.threads.ThreadFeedItem

/** One turn's place among the versions of the same turn (RN `branchTree.ts:7-17`). [index] starts at 1. */
data class ThreadBranchSiblings(val runId: String, val index: Int, val runIds: List<String>) {
    val previousRunId: String? get() = runIds.getOrNull(index - 2)
    val nextRunId: String? get() = runIds.getOrNull(index)
}

/** What a turn follows. A page can start in the middle of a thread, so the turn before may not be loaded. */
internal sealed interface ThreadBranchParent {
    data object Start : ThreadBranchParent
    data class Run(val runId: String) : ThreadBranchParent
    data object NotLoaded : ThreadBranchParent
}

/** What the log says about the thread's own messages (port of iOS `ThreadBranchProjection.swift`). */
internal data class ThreadBranchMessages(
    /** The turn each message started or steered. */
    val runIdByMessageId: Map<String, String>,
    /** Messages a person wrote that started a turn. Steers and messages of agents or automations are not here. */
    val editableMessageIds: Set<String>,
    val steerMessageIds: Set<String>,
    val parentByRunId: Map<String, ThreadBranchParent>,
) {
    /** What the turn of an editable message follows, or null when [messageId] cannot be edited or forked. */
    fun parentOf(messageId: String): ThreadBranchParent? =
        messageId.takeIf(editableMessageIds::contains)?.let(runIdByMessageId::get)?.let(parentByRunId::get)

    companion object {
        val EMPTY = ThreadBranchMessages(emptyMap(), emptySet(), emptySet(), emptyMap())
    }
}

/**
 * Which turns belong to the branch the thread is on (port of `packages/goat2-client/src/branchTree.ts`). A thread that was
 * never rewound is [LINEAR] and hides nothing. A turn whose start is not loaded yet stays visible: nothing here says it
 * was abandoned.
 */
internal data class ThreadBranchProjection(
    val hasBranches: Boolean,
    val activeHeadRunId: String?,
    val activeRunIds: Set<String>,
    val siblingsByRunId: Map<String, ThreadBranchSiblings>,
    /** The branch to return to while the thread is rewound and nothing was sent yet. */
    val rejoinRunId: String?,
    /** The loaded pages hold only turns of a branch that was left. They stay visible, or the page would be blank. */
    val isActiveBranchMissing: Boolean,
    private val knownRunIds: Set<String>,
    private val runByInputId: Map<String, String>,
    private val headChanges: List<Pair<Long, String?>>,
) {
    fun isVisible(item: ThreadFeedItem): Boolean {
        if (!hasBranches || isActiveBranchMissing) return true
        // The feed can lend a waiting message the turn before it, so the log's own answer comes first.
        val run = runByInputId[item.id] ?: item.runId
        if (run != null) return !isAbandoned(run)
        val seq = item.seq ?: return true
        val owner = headChanges.lastOrNull { it.first < seq }?.second ?: return true
        return !isAbandoned(owner)
    }

    /** True for a turn known to sit on another branch. */
    fun isAbandoned(runId: String): Boolean = hasBranches && runId in knownRunIds && runId !in activeRunIds

    /** The versions of [runId] a person can switch to, oldest first. */
    fun optionsFor(runId: String?, label: (number: Int) -> String = { "Version $it" }): List<ThreadSiblingBranchOption> =
        siblingsByRunId[runId]?.runIds.orEmpty().mapIndexed { index, target ->
            ThreadSiblingBranchOption(targetRunId = target, label = label(index + 1), isActive = target == runId)
        }

    companion object {
        val LINEAR = ThreadBranchProjection(
            hasBranches = false, activeHeadRunId = null, activeRunIds = emptySet(), siblingsByRunId = emptyMap(), rejoinRunId = null,
            isActiveBranchMissing = false, knownRunIds = emptySet(), runByInputId = emptyMap(), headChanges = emptyList(),
        )

        fun project(facts: Collection<ThreadLogFact>, runsWithItems: Set<String> = emptySet()): ThreadBranchProjection =
            ThreadBranchTree.read(facts, runsWithItems).projection()
    }
}

/** One pass over the facts of a thread, oldest first. */
internal class ThreadBranchTree private constructor(private val runsWithItems: Set<String>) {
    private class Node(var parent: ThreadBranchParent, var lastSeq: Long, val order: Int)

    private val nodes = LinkedHashMap<String, Node>()
    private val runByInput = HashMap<String, String>()
    private val headChanges = ArrayList<Pair<Long, String?>>()
    private val drawnRuns = HashSet<String>()
    private val acceptedInputs = HashSet<String>()
    private val personInputs = HashSet<String>()
    private val echoedSteers = HashSet<String>()
    private var hasBranches = false
    private var head: String? = null

    /** False until a line says where the thread stands. */
    private var headIsKnown = false

    private val headParent: ThreadBranchParent
        get() = when {
            !headIsKnown -> ThreadBranchParent.NotLoaded
            else -> head?.let { ThreadBranchParent.Run(it) } ?: ThreadBranchParent.Start
        }

    private fun moveHead(seq: Long, next: String?) {
        head = next
        headIsKnown = true
        headChanges.add(seq to next)
    }

    private fun touch(runId: String?, seq: Long) {
        nodes[runId]?.let { it.lastSeq = maxOf(it.lastSeq, seq) }
    }

    /** A page that starts inside a turn has that turn's work but not its start. */
    private fun adoptRunningTurn(runId: String?, seq: Long) {
        if (headIsKnown || runId == null || runId in nodes) return
        nodes[runId] = Node(ThreadBranchParent.NotLoaded, seq, nodes.size)
        moveHead(seq, runId)
    }

    private fun read(fact: ThreadLogFact) {
        when (fact.type) {
            "thread.created" -> headIsKnown = true
            "checkpoint" -> if (fact.hasBranchState) {
                hasBranches = true
                if (head == null) moveHead(fact.seq, fact.activeHeadRunId)
            } else {
                adoptRunningTurn(fact.activeRunId, fact.seq)
            }
            "branch.switched" -> {
                hasBranches = true
                moveHead(fact.seq, fact.activeHeadRunId)
                // The rewind names the turn it replaces, which a partial page may not have placed yet.
                fact.rewoundBeforeRunId?.let { replaced ->
                    val node = nodes.getOrPut(replaced) { Node(ThreadBranchParent.NotLoaded, 0L, nodes.size) }
                    if (node.parent == ThreadBranchParent.NotLoaded) node.parent = headParent
                }
                touch(fact.activeHeadRunId, fact.seq)
            }
            "run.started" -> fact.runId?.let { runId ->
                fact.inputIds.forEach { runByInput[it] = runId }
                drawnRuns += runId
                if (runId in nodes) touch(runId, fact.seq) else nodes[runId] = Node(headParent, fact.seq, nodes.size)
                moveHead(fact.seq, runId)
            }
            "run.finished" -> {
                adoptRunningTurn(fact.runId, fact.seq)
                touch(fact.runId, fact.seq)
            }
            "input.accepted" -> fact.inputId?.let { id ->
                acceptedInputs += id
                if (fact.isPerson) personInputs += id
            }
            "input.delivered" -> if (fact.outcome == "accepted" && fact.runId != null) {
                fact.inputId?.let { runByInput[it] = fact.runId }
            }
            ThreadLogFacts.ECHO -> readEcho(fact)
        }
    }

    private fun readEcho(fact: ThreadLogFact) {
        adoptRunningTurn(fact.runId, fact.seq)
        fact.runId?.let { runId -> fact.inputIds.forEach { runByInput.putIfAbsent(it, runId) } }
        // The input line knows better who wrote a message and how it was sent.
        if (fact.inputIds.any(acceptedInputs::contains)) return
        if (fact.mode == "steer") echoedSteers += fact.inputIds
        if (fact.isPerson) personInputs += fact.inputIds
    }

    fun projection(): ThreadBranchProjection {
        if (!hasBranches) return ThreadBranchProjection.LINEAR
        val children = HashMap<ThreadBranchParent, MutableList<String>>()
        for ((id, node) in nodes) if (node.parent != ThreadBranchParent.NotLoaded) children.getOrPut(node.parent) { mutableListOf() }.add(id)
        val lastSeq = nodes.mapValuesTo(HashMap()) { it.value.lastSeq }
        for ((id, node) in nodes.entries.reversed()) {
            val parent = (node.parent as? ThreadBranchParent.Run)?.runId ?: continue
            lastSeq[parent] = maxOf(lastSeq[parent] ?: continue, lastSeq.getValue(id))
        }
        fun latestChild(parent: ThreadBranchParent): String? =
            children[parent]?.maxWithOrNull(compareBy<String> { lastSeq.getValue(it) }.thenBy { nodes.getValue(it).order })

        val active = LinkedHashSet<String>()
        var cursor = head
        while (cursor != null && active.add(cursor)) cursor = (nodes[cursor]?.parent as? ThreadBranchParent.Run)?.runId
        val siblings = HashMap<String, ThreadBranchSiblings>()
        for (runId in active) {
            val group = nodes[runId]?.let { children[it.parent] } ?: continue
            if (group.size > 1) siblings[runId] = ThreadBranchSiblings(runId, group.indexOf(runId) + 1, group.toList())
        }

        var rejoin = latestChild(headParent)
        val seen = HashSet<String>()
        while (rejoin != null && seen.add(rejoin)) rejoin = latestChild(ThreadBranchParent.Run(rejoin)) ?: break
        val abandoned = nodes.keys - active
        val drawn = drawnRuns + runsWithItems + acceptedInputs.mapNotNull(runByInput::get)
        val isMissing = abandoned.isNotEmpty() && head != null && head !in drawn
        // Nothing of the active branch is here to switch from, so the way back is the newest turn on the page.
        if (isMissing && rejoin == null) rejoin = nodes.keys.lastOrNull(abandoned::contains)
        return ThreadBranchProjection(true, head, active, siblings, rejoin, isMissing, nodes.keys.toSet(), runByInput.toMap(), headChanges.toList())
    }

    /** [deliveries] says which messages were steers. It follows a steer that was declined and then started a turn itself. */
    fun messages(deliveries: Map<String, ThreadInputDelivery>): ThreadBranchMessages {
        val steers = deliveries.filterValues { it.intent.isSteer }.keys + echoedSteers.filter { deliveries[it]?.isExplicit != true }
        return ThreadBranchMessages(
            runIdByMessageId = runByInput.toMap(),
            editableMessageIds = personInputs.filterTo(HashSet()) { it !in steers && runByInput[it] in nodes },
            steerMessageIds = steers,
            parentByRunId = nodes.mapValues { it.value.parent },
        )
    }

    companion object {
        fun read(facts: Collection<ThreadLogFact>, runsWithItems: Set<String> = emptySet()): ThreadBranchTree =
            ThreadBranchTree(runsWithItems).apply { facts.forEach(::read) }
    }
}
