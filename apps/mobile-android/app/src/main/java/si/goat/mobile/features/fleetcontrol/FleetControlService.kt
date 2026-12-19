package si.goat.mobile.features.fleetcontrol

import si.goat.mobile.features.settings.M4CCutoverGateProvider
import si.goat.mobile.features.settings.M4CCutoverGateStatus
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError

interface FleetControlService {
    suspend fun loadFleetSnapshot(): M4CResult<FleetControlSnapshot>
    suspend fun setAgentPaused(agentId: String, paused: Boolean): M4CResult<FleetControlSnapshot>
    suspend fun setRoutinePaused(routineId: String, paused: Boolean): M4CResult<FleetControlSnapshot>
    suspend fun triggerRoutineNow(routineId: String): M4CResult<FleetControlSnapshot>
}

class UnconfiguredFleetControlService : FleetControlService {
    override suspend fun loadFleetSnapshot(): M4CResult<FleetControlSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("loadFleetSnapshot"))

    override suspend fun setAgentPaused(agentId: String, paused: Boolean): M4CResult<FleetControlSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("setAgentPaused($agentId, $paused)"))

    override suspend fun setRoutinePaused(routineId: String, paused: Boolean): M4CResult<FleetControlSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("setRoutinePaused($routineId, $paused)"))

    override suspend fun triggerRoutineNow(routineId: String): M4CResult<FleetControlSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("triggerRoutineNow($routineId)"))
}

class CutoverGatedFleetControlService(
    private val underlying: FleetControlService,
    private val cutoverGate: M4CCutoverGateProvider,
) : FleetControlService {
    private suspend inline fun <T> guarded(
        operation: String,
        block: () -> M4CResult<T>,
    ): M4CResult<T> = when (val gate = cutoverGate.evaluate(operation)) {
        M4CCutoverGateStatus.Allowed -> block()
        is M4CCutoverGateStatus.Blocked -> M4CResult.Failure(M4CServiceError.CutoverBlocked(gate.reason))
    }

    override suspend fun loadFleetSnapshot(): M4CResult<FleetControlSnapshot> =
        guarded("loading fleet control") { underlying.loadFleetSnapshot() }

    override suspend fun setAgentPaused(agentId: String, paused: Boolean): M4CResult<FleetControlSnapshot> =
        guarded("updating agent pause state") { underlying.setAgentPaused(agentId, paused) }

    override suspend fun setRoutinePaused(routineId: String, paused: Boolean): M4CResult<FleetControlSnapshot> =
        guarded("updating routine schedule") { underlying.setRoutinePaused(routineId, paused) }

    override suspend fun triggerRoutineNow(routineId: String): M4CResult<FleetControlSnapshot> =
        guarded("triggering routine run") { underlying.triggerRoutineNow(routineId) }
}

class PreviewFleetControlService(
    initialSnapshot: FleetControlSnapshot = defaultSnapshot(),
) : FleetControlService {
    private val lock = Any()
    private var snapshot: FleetControlSnapshot = initialSnapshot

    @Volatile
    var forcedError: M4CServiceError? = null

    private inline fun mutate(
        transform: (FleetControlSnapshot) -> M4CResult<FleetControlSnapshot>,
    ): M4CResult<FleetControlSnapshot> {
        forcedError?.let { return M4CResult.Failure(it) }
        return synchronized(lock) {
            val res = transform(snapshot)
            if (res is M4CResult.Success) {
                snapshot = res.value
            }
            res
        }
    }

    override suspend fun loadFleetSnapshot(): M4CResult<FleetControlSnapshot> = mutate { M4CResult.Success(it) }

    override suspend fun setAgentPaused(agentId: String, paused: Boolean): M4CResult<FleetControlSnapshot> =
        mutate { current ->
            if (current.agents.none { it.id == agentId }) {
                return@mutate M4CResult.Failure(M4CServiceError.NotFound("Agent $agentId"))
            }
            val updatedAgents = current.agents.map { agent ->
                if (agent.id != agentId) {
                    agent
                } else {
                    val nextStatus = if (paused) FleetAgentStatus.PAUSED else FleetAgentStatus.RUNNING
                    agent.copy(
                        status = nextStatus,
                        activeRunsCount = if (paused) 0 else maxOf(agent.activeRunsCount, 1),
                        lastActivityLabel = if (paused) "Paused just now" else "Resumed just now",
                    )
                }
            }
            M4CResult.Success(current.copy(agents = updatedAgents))
        }

    override suspend fun setRoutinePaused(routineId: String, paused: Boolean): M4CResult<FleetControlSnapshot> =
        mutate { current ->
            if (current.routines.none { it.id == routineId }) {
                return@mutate M4CResult.Failure(M4CServiceError.NotFound("Routine $routineId"))
            }
            val updatedRoutines = current.routines.map { routine ->
                if (routine.id != routineId) {
                    routine
                } else {
                    routine.copy(
                        status = if (paused) FleetRoutineStatus.PAUSED else FleetRoutineStatus.ACTIVE,
                        nextRunLabel = if (paused) "Paused" else "Scheduled next cycle",
                    )
                }
            }
            M4CResult.Success(current.copy(routines = updatedRoutines))
        }

    override suspend fun triggerRoutineNow(routineId: String): M4CResult<FleetControlSnapshot> =
        mutate { current ->
            val target = current.routines.firstOrNull { it.id == routineId }
                ?: return@mutate M4CResult.Failure(M4CServiceError.NotFound("Routine $routineId"))
            if (target.status == FleetRoutineStatus.PAUSED) {
                return@mutate M4CResult.Failure(
                    M4CServiceError.ValidationFailed("Resume ${target.name} before triggering an immediate run."),
                )
            }
            val updatedRoutines = current.routines.map { routine ->
                if (routine.id == routineId) {
                    routine.copy(lastOutcomeLabel = "Triggered manually · Running")
                } else {
                    routine
                }
            }
            M4CResult.Success(current.copy(routines = updatedRoutines))
        }

    companion object {
        fun defaultSnapshot(): FleetControlSnapshot = FleetControlSnapshot(
            agents = listOf(
                FleetAgentItem(
                    id = "bot-goat-lead",
                    name = "GOAT Coordinator",
                    roleSummary = "Manages PR queue, review merges, and mobile release gates",
                    machineName = "mac-studio",
                    ownerLabel = "You",
                    isMyAgent = true,
                    status = FleetAgentStatus.RUNNING,
                    activeRunsCount = 2,
                    modelLabel = "Gemini 4 Neon",
                    lastActivityLabel = "Active now",
                ),
                FleetAgentItem(
                    id = "bot-ci-sweeper",
                    name = "CI Triage Bot",
                    roleSummary = "Monitors goat-ci failures and prepares flaky test repros",
                    machineName = "cc-linux-05",
                    ownerLabel = "You",
                    isMyAgent = true,
                    status = FleetAgentStatus.NEEDS_ATTENTION,
                    activeRunsCount = 1,
                    modelLabel = "Claude Sonnet 4",
                    lastActivityLabel = "4m ago",
                ),
                FleetAgentItem(
                    id = "bot-nightly-qa",
                    name = "Nightly QA Fleet",
                    roleSummary = "Runs end-to-end device matrix checks on staging builds",
                    machineName = "gpu-worker-02",
                    ownerLabel = "Team Fleet",
                    isMyAgent = false,
                    status = FleetAgentStatus.PAUSED,
                    activeRunsCount = 0,
                    modelLabel = "GPT-5.2 Codex",
                    lastActivityLabel = "Paused 1h ago",
                ),
                FleetAgentItem(
                    id = "bot-docs-sync",
                    name = "Docs Sync Bot",
                    roleSummary = "Audits structure/manifest drift across merged pull requests",
                    machineName = "cc-linux-05",
                    ownerLabel = "Team Fleet",
                    isMyAgent = false,
                    status = FleetAgentStatus.IDLE,
                    activeRunsCount = 0,
                    modelLabel = "Claude Sonnet 4",
                    lastActivityLabel = "22m ago",
                ),
            ),
            routines = listOf(
                ScheduledRoutineItem(
                    id = "rtn-ci-digest",
                    name = "Morning CI Digest",
                    botId = "bot-goat-lead",
                    botName = "GOAT Coordinator",
                    machineName = "mac-studio",
                    cadenceLabel = "Daily · 08:30",
                    nextRunLabel = "In 5h",
                    lastOutcomeLabel = "Passed (0 blockers)",
                    status = FleetRoutineStatus.ACTIVE,
                    isMyAgent = true,
                ),
                ScheduledRoutineItem(
                    id = "rtn-stale-pr",
                    name = "Stale PR Sweep",
                    botId = "bot-ci-sweeper",
                    botName = "CI Triage Bot",
                    machineName = "cc-linux-05",
                    cadenceLabel = "Every 4h",
                    nextRunLabel = "In 1h 20m",
                    lastOutcomeLabel = "2 PRs flagged",
                    status = FleetRoutineStatus.ACTIVE,
                    isMyAgent = true,
                ),
                ScheduledRoutineItem(
                    id = "rtn-device-soak",
                    name = "iOS/Android Soak Run",
                    botId = "bot-nightly-qa",
                    botName = "Nightly QA Fleet",
                    machineName = "gpu-worker-02",
                    cadenceLabel = "Nightly · 02:00",
                    nextRunLabel = "Paused",
                    lastOutcomeLabel = "Paused by operator",
                    status = FleetRoutineStatus.PAUSED,
                    isMyAgent = false,
                ),
            ),
            isOffline = false,
        )
    }
}
