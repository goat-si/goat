package si.goat.mobile.core.ffi

import expo.modules.goatpenrs.core.FfiLiveWork
import expo.modules.goatpenrs.core.FfiNativeStopTarget
import expo.modules.goatpenrs.core.FfiWorkflowAgent
import expo.modules.goatpenrs.core.FfiWorkflowPhase
import expo.modules.goatpenrs.core.FfiWorkflowRunView
import expo.modules.goatpenrs.core.LiveWorkHandle
import expo.modules.goatpenrs.core.workflowItemViewJson as nativeWorkflowItemViewJson

/** `workflows_ffi.rs` through the generated bindings. */
internal object DirectWorkflowRunUniFfi : WorkflowRunFfi {
    override fun itemView(itemJson: String): RustWorkflowRun? = nativeWorkflowItemViewJson(itemJson)?.let(::run)

    override fun liveWork(): RustLiveWorkReader = NativeLiveWork(LiveWorkHandle())

    private class NativeLiveWork(private val handle: LiveWorkHandle) : RustLiveWorkReader {
        override fun subscribed(subId: String) = handle.subscribed(subId)
        override fun applyFrameJson(frameJson: String): Boolean = handle.applyFrameJson(frameJson)
        override fun items(): List<RustLiveWork> = handle.items().map(::work)
        override fun hiddenCount(): Int = handle.hiddenCount().toInt()
    }

    private fun work(work: FfiLiveWork) = RustLiveWork(
        taskId = work.taskId, isPending = work.isPending, title = work.title, progress = work.progress, lastToolName = work.lastToolName,
        lastToolSummary = work.lastToolSummary, stopTarget = work.stopTarget?.let(::stop), workflow = work.workflow?.let(::run),
    )

    private fun run(run: FfiWorkflowRunView) = RustWorkflowRun(
        taskId = run.taskId,
        name = run.name,
        status = RustWorkflowRunStatus.valueOf(run.status.name),
        isActive = run.isActive,
        currentPhase = run.currentPhase?.let(::phase),
        phases = run.phases.map(::phase),
        counts = run.counts.let {
            RustWorkflowAgentCounts(it.total.toInt(), it.queued.toInt(), it.running.toInt(), it.completed.toInt(), it.failed.toInt())
        },
        autoOpen = run.autoOpen,
        visibleAgents = run.visibleAgents.map(::agent),
        moreAgents = run.moreAgents.map(::agent),
        hiddenCount = run.hiddenCount.toInt(),
        failureCount = run.failureCount.toInt(),
        inlineFailures = run.inlineFailures.map { RustWorkflowFailure(it.index.toInt(), it.label, it.message) },
        stopTarget = run.stopTarget?.let(::stop),
        usageLimitResetsAt = run.usageLimitResetsAt,
        interruptionReason = run.interruptionReason,
    )

    private fun phase(phase: FfiWorkflowPhase) = RustWorkflowPhase(
        phase.index.toInt(), phase.position.toInt(), phase.count.toInt(), phase.title, phase.detail,
        RustWorkflowPhaseState.valueOf(phase.state.name), phase.done.toInt(), phase.failed.toInt(), phase.running.toInt(),
        phase.queued.toInt(), phase.total.toInt(),
    )

    private fun agent(agent: FfiWorkflowAgent) = RustWorkflowAgent(
        index = agent.index.toInt(), label = agent.label, state = RustWorkflowAgentState.valueOf(agent.state.name), agentId = agent.agentId,
        phaseIndex = agent.phaseIndex?.toInt(), model = agent.model, error = agent.error, lastToolName = agent.lastToolName,
        lastToolSummary = agent.lastToolSummary, tokens = agent.tokens?.toLong(), toolCalls = agent.toolCalls?.toInt(),
        durationMs = agent.durationMs?.toLong(),
    )

    private fun stop(target: FfiNativeStopTarget) = RustNativeStopTarget(target.targetJson, target.subagentId, target.expectedRunId)
}
