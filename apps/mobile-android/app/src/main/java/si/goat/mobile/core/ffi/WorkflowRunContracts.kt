package si.goat.mobile.core.ffi

/** The records of `workflows_ffi.rs`. Every rule about phases, order and limits is in the core. */
internal enum class RustWorkflowRunStatus { QUEUED, RUNNING, COMPLETED, FAILED, INTERRUPTED, CANCELLED, UNKNOWN }

internal enum class RustWorkflowAgentState { QUEUED, RUNNING, COMPLETED, FAILED, STOPPED, UNKNOWN }

internal enum class RustWorkflowPhaseState { WAITING, RUNNING, COMPLETED, FAILED }

internal data class RustWorkflowAgentCounts(val total: Int, val queued: Int, val running: Int, val completed: Int, val failed: Int)

internal data class RustWorkflowPhase(
    val index: Int,
    val position: Int,
    val count: Int,
    val title: String,
    val detail: String?,
    val state: RustWorkflowPhaseState,
    val done: Int,
    val failed: Int,
    val running: Int,
    val queued: Int,
    val total: Int,
)

internal data class RustWorkflowAgent(
    val index: Int,
    val label: String,
    val state: RustWorkflowAgentState,
    val agentId: String? = null,
    val phaseIndex: Int? = null,
    val model: String? = null,
    val error: String? = null,
    val lastToolName: String? = null,
    val lastToolSummary: String? = null,
    val tokens: Long? = null,
    val toolCalls: Int? = null,
    val durationMs: Long? = null,
)

internal data class RustWorkflowFailure(val index: Int, val label: String, val message: String?)

internal data class RustNativeStopTarget(val targetJson: String, val subagentId: String, val expectedRunId: String)

internal data class RustWorkflowRun(
    val taskId: String,
    val name: String?,
    val status: RustWorkflowRunStatus,
    val isActive: Boolean,
    val currentPhase: RustWorkflowPhase?,
    val phases: List<RustWorkflowPhase>,
    val counts: RustWorkflowAgentCounts,
    val autoOpen: Boolean,
    val visibleAgents: List<RustWorkflowAgent>,
    val moreAgents: List<RustWorkflowAgent>,
    val hiddenCount: Int,
    val failureCount: Int,
    val inlineFailures: List<RustWorkflowFailure>,
    val stopTarget: RustNativeStopTarget?,
    val usageLimitResetsAt: String?,
    val interruptionReason: String?,
) {
    val listedAgents: List<RustWorkflowAgent> get() = visibleAgents + moreAgents
}

internal data class RustLiveWork(
    val taskId: String,
    val isPending: Boolean,
    val title: String?,
    val progress: String?,
    val lastToolName: String?,
    val lastToolSummary: String?,
    val stopTarget: RustNativeStopTarget?,
    val workflow: RustWorkflowRun?,
)

/** The running work of one open thread (`LiveWorkHandle`). */
internal interface RustLiveWorkReader {
    fun subscribed(subId: String)
    fun applyFrameJson(frameJson: String): Boolean
    fun items(): List<RustLiveWork>
    fun hiddenCount(): Int
}

internal interface WorkflowRunFfi {
    fun itemView(itemJson: String): RustWorkflowRun?
    fun liveWork(): RustLiveWorkReader
}
