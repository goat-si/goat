package si.goat.mobile.features.threads.agents
/** threadSubagents.ts:39-117. */
object SubagentRoster {
    fun derive(runs: List<TurnRun>, subagents: List<SubagentEntry>): ThreadTurnSubagents? {
        val rolledBackRunIds = runs.filter { it.rolledBack }.map { it.id }.toSet()
        val eligible = subagents.filter { agent ->
            agent.runId == null || agent.runId !in rolledBackRunIds
        }
        val first = eligible.firstOrNull() ?: return null
        val activeRun = runs.lastOrNull { it.active && !it.rolledBack }
        val latestUpdated = eligible.fold(first) { latest, agent ->
            if (agent.updatedAtMs > latest.updatedAtMs) agent else latest
        }
        val latestStartedRun = runs.fold<TurnRun, TurnRun?>(null) { latest, run ->
            if (
                run.startedAtMs != null &&
                run.id !in rolledBackRunIds &&
                (latest == null || run.ordinal > latest.ordinal)
            ) {
                run
            } else {
                latest
            }
        }
        val latestStartedRunHasAgents =
            latestStartedRun != null && eligible.any { it.runId == latestStartedRun.id }
        val runId = activeRun?.id
            ?: if (latestStartedRunHasAgents) latestStartedRun.id else latestUpdated.runId
        val visible = eligible
            .filter { agent ->
                agent.runId == runId || agent.status.isActive || agent.workflow != null
            }
            .sortedWith(compareBy<SubagentEntry> { it.startedAtMs ?: it.updatedAtMs }.thenBy { it.id })
        if (visible.isEmpty()) return null
        var liveCount = 0
        var settledCount = 0
        for (agent in visible) {
            if (agent.status.isActive) liveCount += 1
            else if (agent.status.isTerminal) settledCount += 1
        }
        return ThreadTurnSubagents(
            runId = runId,
            turnActive = activeRun != null,
            latestTurn = runId == null || latestStartedRun == null || runId == latestStartedRun.id,
            subagents = visible,
            liveCount = liveCount,
            settledCount = settledCount,
        )
    }

    fun pillSegment(turn: ThreadTurnSubagents?): SubagentPillSegment? {
        if (turn == null) return null
        if (
            !turn.turnActive &&
            !turn.latestTurn &&
            turn.liveCount == 0 &&
            turn.subagents.none { it.workflow != null }
        ) {
            return null
        }
        val total = turn.subagents.size
        if (turn.liveCount > 0) {
            val agents = if (total == 1) "agent" else "agents"
            return SubagentPillSegment(
                label = "${turn.liveCount}/$total",
                accessibilityLabel = "${turn.liveCount} of $total $agents working",
            )
        }
        val agents = if (turn.settledCount == 1) "agent" else "agents"
        return SubagentPillSegment(
            label = "${turn.settledCount} done",
            accessibilityLabel = "${turn.settledCount} $agents done",
        )
    }
}
