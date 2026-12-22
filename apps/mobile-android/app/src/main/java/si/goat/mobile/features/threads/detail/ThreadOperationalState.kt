package si.goat.mobile.features.threads.detail

import java.text.DateFormat
import java.util.Date
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.navigation.GoatThreadRef

/** ProviderGoal (crates/goat2-contracts/src/goal.rs). */
internal data class ThreadGoal(
    val objective: String,
    val status: String,
    val tokensUsed: Long? = null,
    val tokenBudget: Long? = null,
    val timeUsedSeconds: Long? = null,
    val checks: Long? = null,
) {
    val canPause: Boolean get() = status == "active"
    val canResume: Boolean get() = status != "active" && status != "complete"
    val menuState: ThreadGoalMenuState
        get() = when {
            canPause -> ThreadGoalMenuState.ACTIVE
            canResume -> ThreadGoalMenuState.PAUSED
            else -> ThreadGoalMenuState.NONE
        }
}

/** ProviderWait (crates/goat2-contracts/src/card.rs): the run waits on its model, or the host gave up. */
internal data class ThreadProviderWait(
    val state: String,
    val runId: String,
    val sinceMs: Long?,
    val failureClass: String? = null,
    val failureMessage: String = "",
    val attempt: Int? = null,
    val maxAttempts: Int? = null,
    val nextRetryAtMs: Long? = null,
    val givesUpAtMs: Long? = null,
)

internal data class ThreadBackgroundTask(
    val id: String,
    val label: String?,
    val isSubagent: Boolean,
    /** Scoped key of the child thread, or null when only this thread can stop the task. */
    val childThreadKey: String? = null,
)

/** The ThreadCard fields the composer banners and Resume need. The thread snapshot does not carry them. */
internal data class ThreadOperationalCard(
    val appliedSeq: Long = 0L,
    val activeRunId: String? = null,
    val latestRunOutcome: String? = null,
    val persistencePausedRunId: String? = null,
    val goal: ThreadGoal? = null,
    val providerWait: ThreadProviderWait? = null,
    val needsYou: Boolean = false,
    val processes: List<ThreadBackgroundTask> = emptyList(),
) {
    /** The last run was cut off and nothing is running or waiting for an answer. */
    val hasInterruptedRun: Boolean
        get() = activeRunId == null && !needsYou && latestRunOutcome in INTERRUPTED_OUTCOMES

    companion object {
        private val INTERRUPTED_OUTCOMES = setOf("interrupted", "stopped_by_person", "tools_changed")

        fun parse(card: JSONObject): ThreadOperationalCard {
            val appliedSeq = card.optLong("appliedSeq", 0L)
            // A fence stops the thread: its live run, wait and work are gone (ThreadCard.fenced).
            if (card.optJSONObject("fenced") != null) return ThreadOperationalCard(appliedSeq = appliedSeq)
            return ThreadOperationalCard(
                appliedSeq = appliedSeq,
                activeRunId = card.textOrNull("activeRunId"),
                latestRunOutcome = card.textOrNull("latestRunOutcome"),
                persistencePausedRunId = card.textOrNull("persistencePausedRunId"),
                goal = parseGoal(card.optJSONObject("goal")),
                providerWait = parseProviderWait(card.optJSONObject("providerWait")),
                needsYou = card.optJSONObject("needsYou") != null || card.optInt("openAsks", 0) > 0,
                processes = card.optJSONArray("activeBackgroundProcesses").objects().mapNotNull { process ->
                    val id = process.textOrNull("processId") ?: return@mapNotNull null
                    ThreadBackgroundTask(id, process.textOrNull("label"), isSubagent = false)
                },
            )
        }

        /** Folds the newest read_page answer: its last checkpoint card, then the run and goal lines after it. */
        fun parsePage(rawJson: String): ThreadOperationalCard? {
            val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: return null
            val page = root.optJSONObject("page") ?: root
            var card: ThreadOperationalCard? = null
            for (line in page.optJSONArray("lines").objects().sortedBy { it.optLong("seq", 0L) }) {
                val current = card ?: ThreadOperationalCard()
                when (line.optString("type")) {
                    "checkpoint" -> line.optJSONObject("card")?.let { card = parse(it) }
                    "goal.updated" -> card = current.copy(goal = parseGoal(line.optJSONObject("goal")))
                    "run.started" -> card = current.copy(
                        activeRunId = line.textOrNull("runId"), persistencePausedRunId = null, providerWait = null,
                    )
                    "run.finished" -> {
                        val outcome = line.textOrNull("outcome")
                        val stoppedBy = line.textOrNull("stoppedBy")
                        card = current.copy(
                            activeRunId = null,
                            latestRunOutcome = if (outcome == "interrupted" && stoppedBy == "person") "stopped_by_person" else outcome,
                            persistencePausedRunId = line.textOrNull("runId").takeIf { stoppedBy == "persistence_pause" },
                        )
                    }
                }
            }
            return card
        }

        private fun parseGoal(json: JSONObject?): ThreadGoal? {
            if (json == null) return null
            return ThreadGoal(
                objective = json.textOrNull("objective").orEmpty(),
                status = json.textOrNull("status") ?: return null,
                tokensUsed = json.countOrNull("tokensUsed"),
                tokenBudget = json.countOrNull("tokenBudget"),
                timeUsedSeconds = json.countOrNull("timeUsedSeconds"),
                checks = json.countOrNull("checks"),
            )
        }

        private fun parseProviderWait(json: JSONObject?): ThreadProviderWait? {
            if (json == null) return null
            val failure = json.optJSONObject("failure")
            val retry = json.optJSONObject("retry")
            return ThreadProviderWait(
                state = json.textOrNull("state") ?: return null,
                runId = json.textOrNull("runId") ?: return null,
                sinceMs = json.timeOrNull("since"),
                failureClass = failure?.textOrNull("class"),
                failureMessage = failure?.textOrNull("message").orEmpty(),
                attempt = retry?.countOrNull("attempt")?.toInt(),
                maxAttempts = retry?.countOrNull("maxAttempts")?.toInt(),
                nextRetryAtMs = json.timeOrNull("nextRetryAt"),
                givesUpAtMs = json.timeOrNull("givesUpAt"),
            )
        }
    }
}

private fun JSONObject.textOrNull(key: String): String? =
    if (isNull(key)) null else optString(key, "").trim().ifEmpty { null }

private fun JSONObject.countOrNull(key: String): Long? =
    if (isNull(key)) null else optLong(key, -1L).takeIf { it >= 0L }

private fun JSONObject.timeOrNull(key: String): Long? = LiveGoatCoreClientProjections.parseRfc3339Ms(textOrNull(key).orEmpty())

private fun JSONArray?.objects(): List<JSONObject> =
    if (this == null) emptyList() else (0 until length()).mapNotNull { optJSONObject(it) }

/**
 * Work that goes on after the thread's own turn: its running child threads and its background processes.
 * Children are listed only while the thread itself is idle, as in RN pendingBackgroundTasksFor (shellProjection.ts):
 * during a run the agents capsule already shows them.
 */
internal fun threadBackgroundTasks(
    ref: GoatThreadRef,
    workspace: WorkspaceSnapshot,
    metadata: Map<String, ThreadListItemMetadata>,
    processes: List<ThreadBackgroundTask>,
    parentBusy: Boolean,
): List<ThreadBackgroundTask> {
    if (parentBusy) return processes
    var countedByHost = 0
    val children = workspace.threads.mapNotNull { summary ->
        val scoped = HostScopedThreadId.parse(summary.id, summary.environmentId)
        if (scoped.threadId == ref.threadId && scoped.environmentId == ref.environmentId) {
            countedByHost = summary.childrenRunning
            return@mapNotNull null
        }
        val meta = metadata[summary.id]?.takeIf { summary.isRunning } ?: return@mapNotNull null
        val isChild = (meta.directParentThreadId == ref.threadId && scoped.environmentId == ref.environmentId) ||
            (meta.isRemoteDelegatedChild && meta.rawLaunchedByThreadId == ref.threadId &&
                meta.rawLaunchedByEnvironmentId == ref.environmentId)
        if (isChild) ThreadBackgroundTask(summary.id, summary.title.trim().ifEmpty { null }, true, summary.id) else null
    }
    // The host also counts running children whose cards it did not send.
    val unseen = (children.size until countedByHost).map { ThreadBackgroundTask("child-count:$it", null, isSubagent = true) }
    return children + unseen + processes
}

internal enum class ThreadResumeTarget { QUEUE, PAUSED_RUN, INTERRUPTED_RUN }

/** What Resume in the thread menu continues (RN canResumeThread, threadExecution.ts), or null when nothing can. */
internal fun resolveThreadResumeTarget(
    card: ThreadOperationalCard?,
    hasQueuedMessages: Boolean,
    isStreaming: Boolean,
    canOperate: Boolean,
): ThreadResumeTarget? = when {
    hasQueuedMessages -> ThreadResumeTarget.QUEUE
    card == null || isStreaming || !canOperate || card.needsYou || card.activeRunId != null -> null
    card.persistencePausedRunId != null -> ThreadResumeTarget.PAUSED_RUN
    card.hasInterruptedRun -> ThreadResumeTarget.INTERRUPTED_RUN
    else -> null
}

internal data class ThreadProviderWaitNotice(
    val title: String,
    val detail: String,
    /** The host gave up: Retry sends the run's messages again. Before that it refuses a retry. */
    val offersRecovery: Boolean,
)

/** Words of the operational banners, the same as RN providerWait.ts, threadExecution.ts and useThreadPersistence.ts. */
internal object ThreadOperationalCopy {
    private const val SILENCE_ACTIVITY_MARGIN_MS = 5_000L

    fun pause(ko: Boolean = ComposerCopy.isKorean()) = if (ko) "일시 정지" else "Pause"
    fun resume(ko: Boolean = ComposerCopy.isKorean()) = ComposerCopy.resumeLabel(ko)
    fun clear(ko: Boolean = ComposerCopy.isKorean()) = if (ko) "지우기" else "Clear"
    fun stop(ko: Boolean = ComposerCopy.isKorean()) = if (ko) "중지" else "Stop"
    fun stopping(ko: Boolean = ComposerCopy.isKorean()) = if (ko) "중지하는 중…" else "Stopping…"
    fun retry(ko: Boolean = ComposerCopy.isKorean()) = if (ko) "다시 시도" else "Retry"
    fun changeModel(ko: Boolean = ComposerCopy.isKorean()) = if (ko) "모델 변경" else "Change model"
    fun resumeRun(ko: Boolean = ComposerCopy.isKorean()) = if (ko) "실행 재개" else "Resume run"
    fun goalAction(action: String, ko: Boolean = ComposerCopy.isKorean()) = if (ko) "목표 $action" else "$action goal"
    fun persistence(ko: Boolean = ComposerCopy.isKorean()) = if (ko) "지속 모드" else "Persistence mode"
    fun persistenceAction(action: String, ko: Boolean = ComposerCopy.isKorean()) =
        if (ko) "지속 모드 $action" else "$action Persistence mode"
    fun stopBackground(ko: Boolean = ComposerCopy.isKorean()) = if (ko) "백그라운드 작업 중지" else "Stop background work"
    fun openBackground(ko: Boolean = ComposerCopy.isKorean()) = if (ko) "백그라운드 작업 열기" else "Open background work"
    fun noConfirmation(ko: Boolean = ComposerCopy.isKorean()) =
        if (ko) "아직 확인되지 않았습니다. 다시 시도하기 전에 스레드를 확인하세요."
        else "No confirmation yet. Check the thread before retrying."
    fun couldNotStop(names: List<String>, ko: Boolean = ComposerCopy.isKorean()) =
        if (ko) "중지하지 못했습니다: ${names.joinToString()}" else "Could not stop ${names.joinToString()}"
    fun thisThread(ko: Boolean = ComposerCopy.isKorean()) = if (ko) "이 스레드" else "this thread"

    fun stopUnresponsive(forceStopOffered: Boolean, ko: Boolean = ComposerCopy.isKorean()) = when {
        forceStopOffered && ko -> "실행이 중지 요청에 응답하지 않습니다. 강제 중지를 눌러 종료하세요."
        forceStopOffered -> "Run is not responding to Stop. Tap Force stop to terminate."
        ko -> "실행이 중지 요청에 응답하지 않습니다."
        else -> "Run is not responding to Stop."
    }

    fun providerWait(
        wait: ThreadProviderWait?,
        itemRunning: Boolean,
        lastActivityMs: Long?,
        ko: Boolean = ComposerCopy.isKorean(),
        formatTime: (Long) -> String = { DateFormat.getTimeInstance(DateFormat.MEDIUM).format(Date(it)) },
    ): ThreadProviderWaitNotice? = when (wait?.state) {
        "retrying" -> ThreadProviderWaitNotice(
            title = when (wait.failureClass) {
                "transport_error" -> if (ko) "모델에 다시 연결하는 중" else "Reconnecting to the model"
                "usage_limit" -> if (ko) "공급자가 요청 속도를 제한하고 있습니다" else "The provider is rate limiting"
                "permission_error" -> refused(ko)
                else -> if (ko) "공급자 오류로 다시 시도하는 중" else "The provider is failing; retrying"
            },
            detail = listOfNotNull(
                wait.attempt?.let { attempt ->
                    val max = wait.maxAttempts
                    when {
                        ko -> if (max != null) "시도 $attempt/$max" else "시도 $attempt"
                        max != null -> "Attempt $attempt of $max"
                        else -> "Attempt $attempt"
                    }
                },
                wait.nextRetryAtMs?.let { (if (ko) "다음 시도 " else "next try at ") + formatTime(it) },
                wait.givesUpAtMs?.let { (if (ko) "중단 시각 " else "gives up at ") + formatTime(it) },
                wait.failureMessage.ifEmpty { null },
            ).joinToString(" · "),
            offersRecovery = false,
        )
        // The host ends silence with any event, so newer activity means this notice is stale.
        "silent" -> if (itemRunning ||
            (lastActivityMs != null && wait.sinceMs != null && lastActivityMs > wait.sinceMs + SILENCE_ACTIVITY_MARGIN_MS)
        ) {
            null
        } else {
            val since = wait.sinceMs?.let(formatTime)
            ThreadProviderWaitNotice(
                title = if (ko) "모델이 응답하지 않습니다" else "No response from the model",
                detail = when {
                    ko -> listOfNotNull(since?.let { "$it 이후 응답이 없습니다." }, "중지를 누르면 턴이 끝납니다.").joinToString(" ")
                    else -> listOfNotNull(since?.let { "Nothing since $it." }, "Stop ends the turn.").joinToString(" ")
                },
                offersRecovery = false,
            )
        }
        "exhausted" -> ThreadProviderWaitNotice(
            title = when (wait.failureClass) {
                "transport_error" -> if (ko) "모델과의 연결이 끊어졌습니다" else "Lost the connection to the model"
                "usage_limit" -> if (ko) "공급자가 계속 요청 속도를 제한하고 있습니다" else "Still rate limited by the provider"
                "permission_error" -> refused(ko)
                else -> if (ko) "공급자가 복구되지 않았습니다" else "The provider did not recover"
            },
            detail = wait.failureMessage,
            offersRecovery = true,
        )
        else -> null
    }

    private fun refused(ko: Boolean) = if (ko) "공급자가 요청을 거부했습니다" else "The provider refused the request"

    fun goalTitle(goal: ThreadGoal, working: Boolean, ko: Boolean = ComposerCopy.isKorean()): String = when (goal.status) {
        "active" -> if (working) (if (ko) "목표 진행 중" else "Pursuing goal") else (if (ko) "목표 설정됨" else "Goal set")
        "paused" -> if (ko) "목표 일시 정지됨" else "Goal paused"
        "blocked" -> if (ko) "목표가 막혔습니다" else "Goal blocked"
        "usage_limited" -> if (ko) "목표가 사용 한도에 도달했습니다" else "Goal hit a usage limit"
        "budget_limited" -> if (ko) "목표가 토큰 예산에 도달했습니다" else "Goal reached its token budget"
        "complete" -> if (ko) "목표 완료" else "Goal complete"
        else -> if (ko) "목표" else "Goal"
    }

    fun goalUsage(goal: ThreadGoal, ko: Boolean = ComposerCopy.isKorean()): String? = listOfNotNull(
        goal.tokensUsed?.takeIf { it > 0L }?.let { used ->
            val amount = listOfNotNull(used, goal.tokenBudget).joinToString(" / ", transform = ::formatCompactStatusTokens)
            if (ko) "토큰 $amount" else "$amount tokens"
        },
        goal.timeUsedSeconds?.takeIf { it >= 60L }?.let { seconds ->
            val hours = seconds / 3_600L
            val minutes = seconds % 3_600L / 60L
            if (hours > 0L) "${hours}h ${minutes}m" else "${minutes}m"
        },
        goal.checks?.takeIf { it > 0L }?.let { if (ko) "확인 ${it}회" else if (it == 1L) "1 check" else "$it checks" },
    ).joinToString(" · ").ifEmpty { null }

    fun backgroundTitle(tasks: List<ThreadBackgroundTask>, ko: Boolean = ComposerCopy.isKorean()): String {
        val agents = tasks.count { it.isSubagent }
        val processes = tasks.size - agents
        // A running child holds the thread's completion. A process may run on by itself.
        val waiting = agents > 0
        val only = tasks.singleOrNull()?.label
        if (only != null) {
            return (if (waiting) (if (ko) "대기 중" else "Waiting") else (if (ko) "실행 중" else "Running")) + " · $only"
        }
        val groups = listOfNotNull(
            agents.takeIf { it > 0 }?.let { if (ko) "하위 에이전트 ${it}개" else if (it == 1) "1 subagent" else "$it subagents" },
            processes.takeIf { it > 0 }?.let { if (ko) "명령 ${it}개" else if (it == 1) "1 command" else "$it commands" },
        )
        return if (ko) groups.joinToString(", ") + if (waiting) " 대기 중" else " 실행 중"
        else (if (waiting) "Waiting on " else "Running ") + groups.joinToString(" and ")
    }

    fun persistenceState(status: ThreadPersistenceStatus, ko: Boolean = ComposerCopy.isKorean()): String = when (status) {
        ThreadPersistenceStatus.PAUSING -> if (ko) "일시 정지하는 중…" else "Pausing…"
        ThreadPersistenceStatus.RESUMING -> if (ko) "재개하는 중…" else "Resuming…"
        ThreadPersistenceStatus.STOPPING -> stopping(ko)
        ThreadPersistenceStatus.SYNCING -> if (ko) "동기화하는 중…" else "Syncing…"
        ThreadPersistenceStatus.NEEDS_INPUT -> if (ko) "입력 필요" else "Needs input"
        ThreadPersistenceStatus.GOAL -> if (ko) "목표 컨트롤을 사용하세요" else "Use the goal controls"
        ThreadPersistenceStatus.PAUSED -> if (ko) "일시 정지됨" else "Paused"
        ThreadPersistenceStatus.RUNNING -> if (ko) "실행 중" else "Running"
        ThreadPersistenceStatus.STOPPED -> if (ko) "중지됨" else "Stopped"
        ThreadPersistenceStatus.FAILED -> if (ko) "실패" else "Failed"
        ThreadPersistenceStatus.ON -> if (ko) "켜짐" else "On"
    }
}

internal enum class ThreadPersistenceStatus {
    PAUSING, RESUMING, STOPPING, SYNCING, NEEDS_INPUT, GOAL, PAUSED, RUNNING, STOPPED, FAILED, ON,
}

internal data class ThreadPersistencePresentation(
    val status: ThreadPersistenceStatus,
    val pauseRunId: String? = null,
    val resumeRunId: String? = null,
    val canStop: Boolean = false,
)

/** RN useThreadPersistence.ts: one status, and only the actions the host would accept now. */
internal fun presentThreadPersistence(
    card: ThreadOperationalCard?,
    isStreaming: Boolean,
    isOffline: Boolean,
    isStopping: Boolean,
    hasOpenRequest: Boolean,
    hasQueuedMessages: Boolean,
    canOperate: Boolean,
    pending: ThreadPersistenceStatus?,
): ThreadPersistencePresentation {
    val needsInput = hasOpenRequest || card?.needsYou == true
    val goalActive = card?.goal?.status == "active"
    val pausedRunId = card?.persistencePausedRunId?.takeIf { card.activeRunId == null && !isStreaming }
    val status = when {
        pending != null -> pending
        isStopping -> ThreadPersistenceStatus.STOPPING
        isOffline -> ThreadPersistenceStatus.SYNCING
        needsInput -> ThreadPersistenceStatus.NEEDS_INPUT
        goalActive -> ThreadPersistenceStatus.GOAL
        pausedRunId != null -> ThreadPersistenceStatus.PAUSED
        isStreaming -> ThreadPersistenceStatus.RUNNING
        card?.hasInterruptedRun == true -> ThreadPersistenceStatus.STOPPED
        card?.latestRunOutcome == "failed" -> ThreadPersistenceStatus.FAILED
        else -> ThreadPersistenceStatus.ON
    }
    val live = canOperate && !isOffline
    val canControl = live && !needsInput && !goalActive && !isStopping && pending == null
    return ThreadPersistencePresentation(
        status = status,
        pauseRunId = card?.activeRunId?.takeIf { canControl && isStreaming },
        resumeRunId = pausedRunId?.takeIf { canControl && !hasQueuedMessages },
        canStop = live && isStreaming && !isStopping && pending != ThreadPersistenceStatus.RESUMING,
    )
}
