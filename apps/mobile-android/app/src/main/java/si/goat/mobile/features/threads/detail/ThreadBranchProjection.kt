package si.goat.mobile.features.threads.detail

import si.goat.mobile.features.threads.ThreadFeedItem

/** One turn's place among the versions of the same turn (RN `branchTree.ts:7-17`). */
data class ThreadBranchSiblings(val runId: String, val index: Int, val runIds: List<String>)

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
    private val knownRunIds: Set<String>,
    private val runByInputId: Map<String, String>,
    private val headChanges: List<Pair<Long, String?>>,
) {
    fun isVisible(item: ThreadFeedItem): Boolean {
        if (!hasBranches) return true
        val run = item.runId ?: runByInputId[item.id]
        if (run != null) return run in activeRunIds || run !in knownRunIds
        val seq = item.seq ?: return true
        val owner = headChanges.lastOrNull { it.first < seq }?.second ?: return true
        return owner in activeRunIds || owner !in knownRunIds
    }

    /** The versions of [runId] a person can switch to, oldest first. */
    fun optionsFor(runId: String?, label: (number: Int) -> String = { "Version $it" }): List<ThreadSiblingBranchOption> =
        siblingsByRunId[runId]?.runIds.orEmpty().mapIndexed { index, target ->
            ThreadSiblingBranchOption(targetRunId = target, label = label(index + 1), isActive = target == runId)
        }

    companion object {
        val LINEAR = ThreadBranchProjection(false, null, emptySet(), emptyMap(), null, emptySet(), emptyMap(), emptyList())

        private class Node(val runId: String, val parent: String?, var lastSeq: Long, val order: Int)

        fun project(facts: Collection<ThreadLogFact>): ThreadBranchProjection {
            if (facts.none { it.type == "branch.switched" || it.hasBranchState }) return LINEAR
            val nodes = LinkedHashMap<String, Node>()
            val children = HashMap<String?, MutableList<String>>()
            val runByInputId = HashMap<String, String>()
            val headChanges = ArrayList<Pair<Long, String?>>()
            var head: String? = null
            fun moveHead(seq: Long, next: String?) {
                head = next
                headChanges.add(seq to next)
            }
            for (fact in facts) when (fact.type) {
                "checkpoint" -> if (head == null && fact.hasBranchState) moveHead(fact.seq, fact.activeHeadRunId)
                "branch.switched" -> {
                    moveHead(fact.seq, fact.activeHeadRunId)
                    fact.activeHeadRunId?.let(nodes::get)?.let { it.lastSeq = maxOf(it.lastSeq, fact.seq) }
                }
                "run.started" -> fact.runId?.let { runId ->
                    fact.inputIds.forEach { runByInputId[it] = runId }
                    val known = nodes[runId]
                    if (known != null) {
                        known.lastSeq = maxOf(known.lastSeq, fact.seq)
                    } else {
                        nodes[runId] = Node(runId, head, fact.seq, nodes.size)
                        children.getOrPut(head) { mutableListOf() }.add(runId)
                    }
                    moveHead(fact.seq, runId)
                }
                "input.delivered" -> if (fact.outcome == "accepted" && fact.runId != null) fact.inputId?.let { runByInputId[it] = fact.runId }
                "run.finished" -> fact.runId?.let(nodes::get)?.let { it.lastSeq = maxOf(it.lastSeq, fact.seq) }
            }
            for (node in nodes.values.reversed()) {
                node.parent?.let(nodes::get)?.let { it.lastSeq = maxOf(it.lastSeq, node.lastSeq) }
            }
            fun latest(ids: List<String>?): Node? =
                ids.orEmpty().mapNotNull(nodes::get).maxWithOrNull(compareBy<Node> { it.lastSeq }.thenBy { it.order })

            val active = LinkedHashSet<String>()
            var cursor = head
            while (cursor != null && active.add(cursor)) cursor = nodes[cursor]?.parent
            val siblings = HashMap<String, ThreadBranchSiblings>()
            for (runId in active) {
                val group = nodes[runId]?.let { children[it.parent] } ?: continue
                if (group.size > 1) siblings[runId] = ThreadBranchSiblings(runId, group.indexOf(runId) + 1, group.toList())
            }
            var rejoin = latest(children[head])?.runId
            val seen = HashSet<String>()
            while (rejoin != null && seen.add(rejoin)) rejoin = latest(children[rejoin])?.runId ?: break
            return ThreadBranchProjection(true, head, active, siblings, rejoin, nodes.keys.toSet(), runByInputId, headChanges)
        }
    }
}
