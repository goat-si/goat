package si.goat.mobile.features.prs.detail

import java.net.URI
import java.util.Locale
import si.goat.mobile.features.git.GitInitPatchStrings
import si.goat.mobile.features.prs.data.PullRequestCheck
import si.goat.mobile.features.prs.data.PullRequestCheckStatus
import si.goat.mobile.features.prs.data.PullRequestDetail
import si.goat.mobile.features.prs.data.PullRequestForgeAction
import si.goat.mobile.features.prs.data.PullRequestForgeActionKind
import si.goat.mobile.features.prs.data.PullRequestState

/** When each head-bound action applies (WEB forge/V1PullRequestActions.tsx). The computer checks all of it again. */
internal object PullRequestForgeActionsLogic {
    private val ACTIONS_RUN = Regex("^/([^/]+/[^/]+)/actions/runs/[1-9][0-9]{0,15}(?:/job/[1-9][0-9]{0,15})?/?$")
    private val HOLD_LABELS = setOf("hold", "on-hold", "do-not-merge", "dont-merge")
    private val HOLD_LINE = Regex("^HOLD\\b")
    private val HTML_COMMENT = Regex("<!--.*?-->", RegexOption.DOT_MATCHES_ALL)
    private val BLOCK_MARKERS = Regex("^(?:\\s|[>#*_~|+-]|\\d+[.)]\\s|\\[[ xX]\\]\\s)+")

    fun canPerform(pr: PullRequestDetail, kind: PullRequestForgeActionKind): Boolean {
        if (kind !in pr.capabilities.forgeActions || kind !in pr.viewerPermissions.forgeActions) return false
        if (kind == PullRequestForgeActionKind.DISMISS_REVIEW) return pr.viewerPermissions.requestReviewers
        if (pr.state != PullRequestState.OPEN || pr.headSha.isNullOrBlank()) return false
        val queue = pr.mergeQueue
        return when (kind) {
            PullRequestForgeActionKind.RERUN_FAILED_CHECKS ->
                pr.checks.any { it.status == PullRequestCheckStatus.FAILURE || it.status == PullRequestCheckStatus.CANCELLED }
            PullRequestForgeActionKind.RERUN_ALL_CHECKS -> pr.checks.any { isActionsCheck(pr, it) }
            // Where auto-merge is allowed, enabling it is what puts a pull request into the queue.
            PullRequestForgeActionKind.ENQUEUE_MERGE_QUEUE ->
                queue?.enabled == true && queue.entryState == null && !queue.autoMergeAllowed && !isHeld(pr)
            PullRequestForgeActionKind.DEQUEUE_MERGE_QUEUE -> queue?.enabled == true && queue.entryState != null
            else -> true
        }
    }

    fun available(pr: PullRequestDetail): Set<PullRequestForgeActionKind> =
        PullRequestForgeActionKind.entries.filterTo(LinkedHashSet()) { canPerform(pr, it) }

    /** Checks of other services, which "Re-run all" leaves alone. */
    fun otherChecks(pr: PullRequestDetail): Int = pr.checks.count { !isActionsCheck(pr, it) }

    private fun isActionsCheck(pr: PullRequestDetail, check: PullRequestCheck): Boolean {
        val url = check.url?.let { runCatching { URI(it) }.getOrNull() } ?: return false
        val host = changeRequestHost(pr.url) ?: return false
        if (url.scheme != "https" || url.userInfo != null || !url.host.orEmpty().equals(host, ignoreCase = true)) return false
        return ACTIONS_RUN.matchEntire(url.path.orEmpty())?.groupValues?.get(1).equals(pr.repository, ignoreCase = true)
    }

    /** The author asked not to merge yet: a draft, a hold label, or a line that starts with HOLD (WEB forge/pullRequestHold.ts). */
    fun isHeld(pr: PullRequestDetail): Boolean {
        if (pr.isDraft || pr.labels.any { labelKey(it.name) in HOLD_LABELS }) return true
        var fence: String? = null
        return HTML_COMMENT.replace(pr.body, "").lineSequence().any { raw ->
            val line = raw.trim()
            val marker = line.take(3).takeIf { it == "```" || it == "~~~" }
            if (marker != null && (fence == null || fence == marker)) {
                fence = if (fence == null) marker else null
                false
            } else {
                fence == null && HOLD_LINE.containsMatchIn(BLOCK_MARKERS.replace(line, "").trimStart('`'))
            }
        }
    }

    private fun labelKey(name: String): String =
        name.trim().lowercase(Locale.ROOT).replace("'", "").replace("\u2019", "").replace(Regex("[^a-z0-9]+"), "-").trim('-')
}

internal fun changeRequestHost(url: String?): String? = url?.let { runCatching { URI(it).host }.getOrNull() }

/** A head-bound action that waits for the person to confirm it. */
data class PullRequestForgeConfirmation(
    val title: String,
    val message: String,
    val confirmLabel: String,
    val destructive: Boolean,
    val action: PullRequestForgeAction,
)

/** EN/KO copy for re-running checks, the merge queue, workflow runs, deployment reviews and dismissed reviews. */
internal object PullRequestForgeActionStrings {
    private fun pick(locale: Locale, ko: String, en: String) = if (GitInitPatchStrings.isKorean(locale)) ko else en

    fun rerunFailed(l: Locale) = pick(l, "실패한 검사 다시 실행", "Re-run failed checks")
    fun rerunAll(l: Locale) = pick(l, "모든 검사 다시 실행", "Re-run all checks")
    fun rerun(l: Locale) = pick(l, "다시 실행", "Re-run")
    fun rerunFailedBody(l: Locale) =
        pick(l, "최신 커밋에서 실패하거나 취소된 작업을 다시 실행해요.", "Runs the failed and cancelled jobs on the latest commit again.")
    fun rerunAllBody(others: Int, l: Locale): String {
        val body = pick(l, "최신 커밋의 모든 GitHub Actions 작업을 다시 실행해요.", "Runs every GitHub Actions job on the latest commit again.")
        if (others == 0) return body
        return body + " " + pick(l, "다른 서비스의 검사 ${others}개는 그대로예요.", "Checks from other services stay as they are ($others).")
    }

    fun mergeQueue(l: Locale) = pick(l, "병합 대기열", "Merge queue")
    fun enqueue(l: Locale) = pick(l, "병합 대기열에 추가", "Add to merge queue")
    fun dequeue(l: Locale) = pick(l, "병합 대기열에서 제거", "Remove from merge queue")
    fun add(l: Locale) = pick(l, "추가", "Add")
    fun remove(l: Locale) = pick(l, "제거", "Remove")
    fun enqueueBody(base: String, l: Locale) = pick(
        l, "차례가 되고 필요한 검사를 통과하면 $base 브랜치에 병합돼요.",
        "It merges into $base when its turn comes and the required checks pass.",
    )
    fun dequeueBody(l: Locale) = pick(
        l, "이미 병합이 시작됐다면 제거되지 않을 수 있어요. 나중에 다시 추가할 수 있어요.",
        "If its merge has already started, it may still go through. You can add it again later.",
    )

    fun workflows(l: Locale) = pick(l, "워크플로 실행", "Workflow runs")
    fun workflowRun(l: Locale) = pick(l, "실행", "Run")
    fun noRuns(l: Locale) = pick(l, "이 커밋의 워크플로 실행이 없어요", "No workflow runs for this commit")
    fun noJobs(l: Locale) = pick(l, "표시할 작업이 없어요", "No jobs to show")
    fun runWorkflow(l: Locale) = pick(l, "워크플로 실행하기", "Run a workflow")
    fun noWorkflows(l: Locale) = pick(l, "직접 실행할 수 있는 워크플로가 없어요", "No workflow can be started by hand")
    fun choose(l: Locale) = pick(l, "선택", "Choose")
    fun dispatch(l: Locale) = pick(l, "실행", "Run workflow")
    fun cancelRun(l: Locale) = pick(l, "실행 취소하기", "Cancel run")
    fun cancelRunTitle(l: Locale) = pick(l, "이 실행을 취소할까요?", "Cancel this run?")
    fun cancelRunBody(name: String, l: Locale) = pick(l, "$name 실행 중인 작업이 멈춰요.", "The running jobs of $name stop.")
    fun keepRunning(l: Locale) = pick(l, "계속 실행", "Keep running")

    fun waiting(l: Locale) = pick(l, "승인 대기", "Waiting for review")
    fun reviewDeployment(environment: String, l: Locale) = pick(l, "$environment 배포를 검토할까요?", "Review the deployment to $environment?")
    fun reviewDeploymentBody(l: Locale) =
        pick(l, "승인하면 워크플로가 이 환경에 배포해요. 거부하면 배포가 멈춰요.", "Approving lets the workflow deploy to this environment. Rejecting stops it.")
    fun comment(l: Locale) = pick(l, "댓글 (선택)", "Comment (optional)")
    fun approve(l: Locale) = pick(l, "승인", "Approve")
    fun reject(l: Locale) = pick(l, "거부", "Reject")
    fun headChanged(l: Locale) = pick(
        l, "그사이 새 커밋이 올라왔어요. 풀 리퀘스트를 새로고침한 다음 검토해 주세요.",
        "New commits arrived. Refresh the pull request before you review its deployments.",
    )

    fun dismissReview(l: Locale) = pick(l, "리뷰 무효화", "Dismiss review")
    fun dismissReviewTitle(author: String, l: Locale) = pick(l, "$author 님의 리뷰를 무효화할까요?", "Dismiss the review by $author?")
    fun dismissReason(l: Locale) = pick(l, "이유", "Reason")
    fun dismissFailed(l: Locale) = pick(l, "리뷰를 무효화하지 못했어요", "Couldn't dismiss the review")
    fun actionFailed(l: Locale) = pick(l, "작업을 완료하지 못했어요", "Couldn't complete the action")
    fun tryAgain(l: Locale) = pick(l, "다시 시도해 주세요.", "Try again.")

    /** GitHub's state words. One this app does not know is shown as it came. */
    fun state(raw: String?, l: Locale): String? = when (raw?.lowercase(Locale.ROOT)) {
        null, "" -> null
        "success" -> pick(l, "성공", "Successful")
        "failure", "startup_failure" -> pick(l, "실패", "Failed")
        "error" -> pick(l, "오류", "Error")
        "timed_out" -> pick(l, "시간 초과", "Timed out")
        "cancelled" -> pick(l, "취소됨", "Cancelled")
        "skipped" -> pick(l, "건너뜀", "Skipped")
        "neutral" -> pick(l, "중립", "Neutral")
        "stale" -> pick(l, "오래됨", "Stale")
        "action_required" -> pick(l, "조치 필요", "Action required")
        "in_progress" -> pick(l, "진행 중", "In progress")
        "queued", "requested" -> pick(l, "대기 중", "Queued")
        "pending" -> pick(l, "보류 중", "Pending")
        "waiting" -> pick(l, "승인 대기", "Waiting")
        "inactive" -> pick(l, "비활성", "Inactive")
        "awaiting_checks" -> pick(l, "검사 대기", "Awaiting checks")
        "mergeable" -> pick(l, "병합 가능", "Ready to merge")
        "locked" -> pick(l, "병합 중", "Merging")
        "unmergeable" -> pick(l, "병합 불가", "Can't merge")
        else -> raw.replace('_', ' ')
    }

    fun confirmation(pr: PullRequestDetail, kind: PullRequestForgeActionKind, l: Locale): PullRequestForgeConfirmation? {
        val head = pr.headSha?.takeIf { it.isNotBlank() } ?: return null
        return when (kind) {
            PullRequestForgeActionKind.RERUN_FAILED_CHECKS -> PullRequestForgeConfirmation(
                rerunFailed(l), rerunFailedBody(l), rerun(l), destructive = false,
                PullRequestForgeAction.RerunChecks(head, failedOnly = true),
            )
            PullRequestForgeActionKind.RERUN_ALL_CHECKS -> PullRequestForgeConfirmation(
                rerunAll(l), rerunAllBody(PullRequestForgeActionsLogic.otherChecks(pr), l), rerun(l), destructive = false,
                PullRequestForgeAction.RerunChecks(head, failedOnly = false),
            )
            PullRequestForgeActionKind.ENQUEUE_MERGE_QUEUE -> PullRequestForgeConfirmation(
                enqueue(l), enqueueBody(pr.baseBranch, l), add(l), destructive = false,
                PullRequestForgeAction.MergeQueue(head, enqueue = true),
            )
            PullRequestForgeActionKind.DEQUEUE_MERGE_QUEUE -> PullRequestForgeConfirmation(
                dequeue(l), dequeueBody(l), remove(l), destructive = true,
                PullRequestForgeAction.MergeQueue(head, enqueue = false),
            )
            else -> null
        }
    }
}
