package si.goat.mobile.features.prs.data

import org.json.JSONArray
import org.json.JSONObject

/**
 * The pull request actions that carry arguments of their own (PullRequestAction in forge_pr_write.rs). They are apart from
 * [PullRequestAction] because the computer refuses them without the head, run or review they are about
 * (pr_writes_authorization.rs), and [PullRequestForgeAction] makes a call without it impossible to write.
 */
enum class PullRequestForgeActionKind(val wire: String) {
    RERUN_FAILED_CHECKS("rerun-failed-checks"),
    RERUN_ALL_CHECKS("rerun-all-checks"),
    CANCEL_WORKFLOW_RUN("cancel-workflow-run"),
    DISPATCH_WORKFLOW("dispatch-workflow"),
    APPROVE_DEPLOYMENT("approve-deployment"),
    REJECT_DEPLOYMENT("reject-deployment"),
    ENQUEUE_MERGE_QUEUE("enqueue-merge-queue"),
    DEQUEUE_MERGE_QUEUE("dequeue-merge-queue"),
    DISMISS_REVIEW("dismiss-review"),
}

sealed interface PullRequestForgeAction {
    val kind: PullRequestForgeActionKind

    data class RerunChecks(val headSha: String, val failedOnly: Boolean) : PullRequestForgeAction {
        override val kind =
            if (failedOnly) PullRequestForgeActionKind.RERUN_FAILED_CHECKS else PullRequestForgeActionKind.RERUN_ALL_CHECKS
    }

    data class MergeQueue(val headSha: String, val enqueue: Boolean) : PullRequestForgeAction {
        override val kind =
            if (enqueue) PullRequestForgeActionKind.ENQUEUE_MERGE_QUEUE else PullRequestForgeActionKind.DEQUEUE_MERGE_QUEUE
    }

    data class CancelRun(val headSha: String, val runId: Long) : PullRequestForgeAction {
        override val kind = PullRequestForgeActionKind.CANCEL_WORKFLOW_RUN
    }

    data class DispatchWorkflow(val headSha: String, val workflowId: Long, val inputs: Map<String, String>) : PullRequestForgeAction {
        override val kind = PullRequestForgeActionKind.DISPATCH_WORKFLOW
    }

    data class ReviewDeployment(
        val headSha: String,
        val runId: Long,
        val environmentIds: List<Long>,
        val approve: Boolean,
        val message: String,
    ) : PullRequestForgeAction {
        override val kind =
            if (approve) PullRequestForgeActionKind.APPROVE_DEPLOYMENT else PullRequestForgeActionKind.REJECT_DEPLOYMENT
    }

    data class DismissReview(val reviewId: String, val message: String) : PullRequestForgeAction {
        override val kind = PullRequestForgeActionKind.DISMISS_REVIEW
    }
}

/** PullRequestActionInput (forge_pr_write.rs). Only the keys the computer accepts for this action. */
internal fun PullRequestForgeAction.toWire(): JSONObject = JSONObject().put("action", kind.wire).also { json ->
    when (this) {
        is PullRequestForgeAction.RerunChecks -> json.put("headSha", headSha)
        is PullRequestForgeAction.MergeQueue -> json.put("headSha", headSha)
        is PullRequestForgeAction.CancelRun -> json.put("headSha", headSha).put("runId", runId)
        is PullRequestForgeAction.DispatchWorkflow ->
            json.put("headSha", headSha).put("workflowId", workflowId).put("workflowInputs", JSONObject(inputs))
        is PullRequestForgeAction.ReviewDeployment ->
            json.put("headSha", headSha).put("runId", runId).put("environmentIds", JSONArray(environmentIds)).put("message", message)
        is PullRequestForgeAction.DismissReview -> json.put("reviewId", reviewId).put("message", message)
    }
}

/** PullRequestMergeQueue (forge.rs). [entryState] is null while the pull request is not in the queue. */
data class PullRequestMergeQueue(val enabled: Boolean, val autoMergeAllowed: Boolean, val entryState: String?)

/** WorkflowRun (command_types.rs). */
data class PullRequestWorkflowRun(
    val id: Long,
    val name: String,
    val runNumber: Int,
    val attempt: Int,
    val status: String,
    val conclusion: String?,
    val event: String,
    val url: String?,
) {
    /** What the run ended as, or where it is now. */
    val outcome: String get() = conclusion ?: status

    /** The computer cancels only these runs (actions_ci_runs.rs, actions_ci.rs). */
    val canCancel: Boolean
        get() = status in setOf("queued", "in_progress") && event in setOf("push", "pull_request", "pull_request_target")
}

data class PullRequestWorkflowJob(val id: Long, val name: String, val status: String, val conclusion: String?)

enum class PullRequestWorkflowInputKind(val wire: String) {
    STRING("string"),
    BOOLEAN("boolean"),
    CHOICE("choice"),
    NUMBER("number"),
    ENVIRONMENT("environment"),
}

data class PullRequestWorkflowInput(
    val name: String,
    val description: String,
    val kind: PullRequestWorkflowInputKind,
    val required: Boolean,
    val defaultValue: String?,
    val options: List<String>,
) {
    val label: String get() = description.ifBlank { name }
}

/** A workflow the person can start by hand (DispatchWorkflow in command_types.rs). */
data class PullRequestDispatchWorkflow(val id: Long, val name: String, val inputs: List<PullRequestWorkflowInput>)

/** PullRequestWorkflowRuns (command_types.rs). [workflows] is null when they were not asked for or are not known. */
data class PullRequestWorkflowRuns(
    val runs: List<PullRequestWorkflowRun>,
    val jobs: List<PullRequestWorkflowJob>,
    val workflows: List<PullRequestDispatchWorkflow>?,
    val truncated: Boolean,
)

data class PullRequestDeployment(val id: Long, val environment: String, val state: String?, val environmentUrl: String?)

/** One environment of one workflow run that waits for somebody to approve it. */
data class PullRequestPendingDeployment(val runId: Long, val environmentId: Long, val environment: String, val canApprove: Boolean)

/** PullRequestDeployments (command_types.rs), one entry of [pending] per environment. */
data class PullRequestDeployments(
    val headSha: String,
    val deployments: List<PullRequestDeployment>,
    val pending: List<PullRequestPendingDeployment>,
    val truncated: Boolean,
)
