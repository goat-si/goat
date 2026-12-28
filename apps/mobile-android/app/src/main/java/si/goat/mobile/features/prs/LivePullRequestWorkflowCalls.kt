package si.goat.mobile.features.prs

import org.json.JSONObject
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.prs.data.PullRequestDeployment
import si.goat.mobile.features.prs.data.PullRequestDeployments
import si.goat.mobile.features.prs.data.PullRequestDispatchWorkflow
import si.goat.mobile.features.prs.data.PullRequestForgeActionKind
import si.goat.mobile.features.prs.data.PullRequestMergeQueue
import si.goat.mobile.features.prs.data.PullRequestPendingDeployment
import si.goat.mobile.features.prs.data.PullRequestRef
import si.goat.mobile.features.prs.data.PullRequestWorkflowInput
import si.goat.mobile.features.prs.data.PullRequestWorkflowInputKind
import si.goat.mobile.features.prs.data.PullRequestWorkflowJob
import si.goat.mobile.features.prs.data.PullRequestWorkflowRun
import si.goat.mobile.features.prs.data.PullRequestWorkflowRuns

/** The runs on the head; the jobs of [runId] with it. The computer refuses [runId] together with [includeWorkflows]. */
internal suspend fun LivePullRequestCoreCalls.loadPullRequestWorkflowRuns(
    ref: PullRequestRef,
    runId: Long? = null,
    includeWorkflows: Boolean = false,
): CoreValueResult<PullRequestWorkflowRuns> {
    val extra = JSONObject()
    if (runId != null) extra.put("runId", runId) else if (includeWorkflows) extra.put("includeWorkflows", true)
    return readPullRequest(ref, "pull_request_workflow_runs", extra, LivePullRequestWorkflowParsers::workflowRuns)
}

internal suspend fun LivePullRequestCoreCalls.loadPullRequestDeploymentPage(ref: PullRequestRef): CoreValueResult<PullRequestDeployments> =
    readPullRequest(ref, "pull_request_deployments", JSONObject(), LivePullRequestWorkflowParsers::deployments)

internal object LivePullRequestWorkflowParsers {
    fun mergeQueue(obj: JSONObject?): PullRequestMergeQueue? = obj?.let {
        PullRequestMergeQueue(it.optBoolean("enabled", false), it.optBoolean("autoMergeAllowed", false), it.optStrOrNull("entryState"))
    }

    fun actionKinds(holder: JSONObject): Set<PullRequestForgeActionKind> {
        val names = holder.optJSONArray("actions") ?: return emptySet()
        val sent = (0 until names.length()).mapTo(HashSet()) { names.optString(it).trim() }
        return PullRequestForgeActionKind.entries.filterTo(LinkedHashSet()) { it.wire in sent }
    }

    fun workflowRuns(root: JSONObject): PullRequestWorkflowRuns {
        val payload = root.optJSONObject("pullRequestWorkflowRuns") ?: root
        return PullRequestWorkflowRuns(
            runs = payload.optJSONArray("runs").mapObjects { run ->
                PullRequestWorkflowRun(
                    id = run.optLong("id"),
                    name = run.optString("name"),
                    runNumber = run.optInt("runNumber"),
                    attempt = run.optInt("attempt", 1),
                    status = run.optString("status"),
                    conclusion = run.optStrOrNull("conclusion"),
                    event = run.optString("event"),
                    url = run.optStrOrNull("url"),
                ).takeIf { it.id > 0L }
            }.distinctBy { it.id },
            jobs = payload.optJSONArray("jobs").mapObjects { job ->
                PullRequestWorkflowJob(job.optLong("id"), job.optString("name"), job.optString("status"), job.optStrOrNull("conclusion"))
                    .takeIf { it.id > 0L }
            }.distinctBy { it.id },
            workflows = payload.optJSONArray("workflows")?.mapObjects { flow ->
                PullRequestDispatchWorkflow(flow.optLong("id"), flow.optString("name"), flow.optJSONArray("inputs").mapObjects(::input).distinctBy { it.name })
                    .takeIf { it.id > 0L }
            }?.distinctBy { it.id },
            truncated = payload.optBoolean("truncated", false),
        )
    }

    private fun input(field: JSONObject): PullRequestWorkflowInput {
        val options = field.optJSONArray("options")
        return PullRequestWorkflowInput(
            name = field.optString("name"),
            description = field.optString("description"),
            kind = PullRequestWorkflowInputKind.entries.firstOrNull { it.wire == field.optString("type") } ?: PullRequestWorkflowInputKind.STRING,
            required = field.optBoolean("required", false),
            // An empty default is a value of its own, so it is not read as "none".
            defaultValue = if (field.isNull("defaultValue")) null else field.optString("defaultValue"),
            options = if (options == null) emptyList() else (0 until options.length()).map { options.optString(it) },
        )
    }

    fun deployments(root: JSONObject): PullRequestDeployments {
        val payload = root.optJSONObject("pullRequestDeployments") ?: root
        return PullRequestDeployments(
            headSha = payload.optString("headSha"),
            deployments = payload.optJSONArray("deployments").mapObjects {
                PullRequestDeployment(it.optLong("id"), it.optString("environment"), it.optStrOrNull("state"), it.optStrOrNull("environmentUrl"))
                    .takeIf { deployment -> deployment.id > 0L }
            }.distinctBy { it.id },
            pending = payload.optJSONArray("pendingReviews").mapObjects { review ->
                review.optJSONArray("environments").mapObjects { environment ->
                    PullRequestPendingDeployment(
                        runId = review.optLong("runId"),
                        environmentId = environment.optLong("id"),
                        environment = environment.optString("name"),
                        canApprove = review.optBoolean("canApprove", false),
                    )
                }
            }.flatten().distinctBy { it.runId to it.environmentId },
            truncated = payload.optBoolean("truncated", false),
        )
    }
}
