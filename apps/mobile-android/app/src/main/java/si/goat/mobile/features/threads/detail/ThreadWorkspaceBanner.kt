package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import java.util.UUID
import kotlinx.coroutines.launch
import org.json.JSONObject
import si.goat.mobile.R
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.designsystem.components.GoatPillButton
import si.goat.mobile.designsystem.components.GoatPrimaryButton
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc

internal enum class ThreadWorktreeGap { CLEANED, MISSING, SETUP_INCOMPLETE }

/** A thread's worktree that is not ready to work in (RN `ThreadWorkspaceBanner.tsx`). */
internal data class ThreadWorktreeProblem(val gap: ThreadWorktreeGap, val path: String?, val branch: String?, val canRestoreInPlace: Boolean) {
    companion object {
        fun of(status: JSONObject): ThreadWorktreeProblem? {
            val gap = when (status.optString("state")) {
                "cleaned" -> ThreadWorktreeGap.CLEANED
                "missing" -> ThreadWorktreeGap.MISSING
                "present" -> if (status.optBoolean("setupIncomplete", false)) ThreadWorktreeGap.SETUP_INCOMPLETE else return null
                else -> return null
            }
            return ThreadWorktreeProblem(gap, status.text("worktreePath"), status.text("branch"), status.optBoolean("recreatable", true))
        }
    }
}

internal data class ThreadWorktreeRestored(val from: String, val startedFrom: String?, val branch: String, val setupStarted: Boolean)

/** `get_thread_workspace_status` and `restore_thread_workspace` for one thread, on the machine that owns it. */
internal class ThreadWorkspaceCalls(private val coreClient: GoatCoreClient, private val threadKey: String) {
    suspend fun problem(): ThreadWorktreeProblem? {
        val result = call("get_thread_workspace_status", JSONObject()) as? CoreValueResult.Success ?: return null
        return ThreadWorktreeProblem.of(result.value.optJSONObject("threadWorkspaceStatus") ?: result.value)
    }

    suspend fun restore(fresh: Boolean): CoreValueResult<ThreadWorktreeRestored> =
        when (val result = call("restore_thread_workspace", JSONObject().put("mode", if (fresh) "fresh" else "restore"))) {
            is CoreValueResult.Failure -> result
            is CoreValueResult.Success -> {
                val value = result.value.optJSONObject("threadWorkspaceRestore") ?: result.value
                CoreValueResult.Success(ThreadWorktreeRestored(
                    from = value.optString("restoredFrom"), startedFrom = value.text("startedFrom"),
                    branch = value.optString("branch"), setupStarted = value.optString("setupScript") == "started",
                ))
            }
        }

    private suspend fun call(method: String, params: JSONObject): CoreValueResult<JSONObject> {
        val rpc = coreClient as? LiveViewHostRpc ?: return CoreValueResult.Failure("This action requires a connected host.", isUnavailable = true)
        val scoped = HostScopedThreadId.parse(threadKey)
        val (transport, machine) = ThreadRequestWireParser.resolveFleetTransportAndMachine(coreClient, scoped.environmentId.ifBlank { null })
        params.put("threadId", scoped.threadId)
        machine?.let { params.put("machine", it) }
        return when (val result = rpc.performLiveViewRpc(transport, method, params, "crq-${UUID.randomUUID()}")) {
            is CoreValueResult.Failure -> result
            is CoreValueResult.Success -> CoreValueResult.Success(runCatching { JSONObject(result.value) }.getOrNull() ?: JSONObject())
        }
    }
}

private fun JSONObject.text(key: String): String? = if (isNull(key)) null else optString(key, "").trim().ifEmpty { null }

private enum class WorkspaceAction { RESTORE, FRESH }

/** Tells that the worktree is gone and offers it back, or a new one. Nothing shows while the worktree is fine. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun ThreadWorkspaceBannerSlot(
    coreClient: GoatCoreClient,
    threadKey: String,
    isOnline: Boolean,
    canOperateThread: Boolean,
    turnEpoch: Any?,
) {
    val calls = remember(coreClient, threadKey) { ThreadWorkspaceCalls(coreClient, threadKey) }
    var problem by remember(calls) { mutableStateOf<ThreadWorktreeProblem?>(null) }
    var restored by remember(calls) { mutableStateOf<ThreadWorktreeRestored?>(null) }
    var busy by remember(calls) { mutableStateOf<WorkspaceAction?>(null) }
    var error by remember(calls) { mutableStateOf<String?>(null) }
    val scope = rememberCoroutineScope()
    LaunchedEffect(calls, isOnline, turnEpoch) { if (isOnline) problem = calls.problem() }

    val done = restored
    val current = problem
    if (done == null && current == null) return
    ThreadNoticeCard(Modifier.testTag("thread_workspace_banner")) {
        if (done != null) {
            NoticeTitle(restoredSummary(done, current?.branch))
            restoredLoss(done, current?.branch)?.let { NoticeText(it) }
            GoatPillButton(text = stringResource(R.string.b22t_dismiss), onClick = { restored = null; problem = null })
            return@ThreadNoticeCard
        }
        val gap = current ?: return@ThreadNoticeCard
        NoticeTitle(stringResource(when (gap.gap) {
            ThreadWorktreeGap.CLEANED -> R.string.b22t_worktree_cleaned
            ThreadWorktreeGap.MISSING -> R.string.b22t_worktree_missing
            ThreadWorktreeGap.SETUP_INCOMPLETE -> R.string.b22t_worktree_setup_incomplete
        }))
        NoticeText(problemDetail(gap))
        error?.let { message ->
            Text(
                text = stringResource(R.string.b22t_worktree_restore_failed, message),
                style = PendingNoteStyle, color = GoatTheme.colors.danger,
                modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
            )
        }
        val run: (WorkspaceAction) -> Unit = { action ->
            busy = action
            error = null
            scope.launch {
                when (val result = calls.restore(fresh = action == WorkspaceAction.FRESH)) {
                    is CoreValueResult.Success -> restored = result.value
                    is CoreValueResult.Failure -> error = result.message
                }
                busy = null
            }
        }
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            val setupOnly = gap.gap == ThreadWorktreeGap.SETUP_INCOMPLETE
            if (setupOnly || gap.canRestoreInPlace) {
                val label = when (gap.gap) {
                    ThreadWorktreeGap.CLEANED -> R.string.b22t_worktree_restore
                    ThreadWorktreeGap.MISSING -> R.string.b22t_worktree_recreate
                    ThreadWorktreeGap.SETUP_INCOMPLETE -> R.string.b22t_worktree_run_setup
                }
                GoatPrimaryButton(
                    text = stringResource(if (busy == WorkspaceAction.RESTORE) R.string.b22t_working else label),
                    enabled = canOperateThread && isOnline && busy == null, onClick = { run(WorkspaceAction.RESTORE) },
                )
            }
            if (!setupOnly) GoatPillButton(
                text = stringResource(if (busy == WorkspaceAction.FRESH) R.string.b22t_working else R.string.b22t_worktree_start_fresh),
                enabled = canOperateThread && isOnline && busy == null, onClick = { run(WorkspaceAction.FRESH) },
            )
        }
    }
}

@Composable
private fun problemDetail(problem: ThreadWorktreeProblem): String = when {
    problem.gap == ThreadWorktreeGap.SETUP_INCOMPLETE -> stringResource(R.string.b22t_worktree_setup_incomplete_detail)
    !problem.canRestoreInPlace && problem.path != null -> stringResource(R.string.b22t_worktree_put_back_at, problem.path)
    !problem.canRestoreInPlace -> stringResource(R.string.b22t_worktree_put_back)
    problem.gap == ThreadWorktreeGap.CLEANED -> stringResource(R.string.b22t_worktree_cleaned_detail)
    problem.branch != null -> stringResource(R.string.b22t_worktree_missing_detail_branch, problem.branch)
    else -> stringResource(R.string.b22t_worktree_missing_detail)
}

@Composable
private fun restoredSummary(result: ThreadWorktreeRestored, previousBranch: String?): String {
    val summary = when (result.from) {
        "present" -> stringResource(R.string.b22t_restored_present)
        "snapshot" -> stringResource(R.string.b22t_restored_snapshot, result.branch)
        "branch" -> stringResource(R.string.b22t_restored_branch, result.branch)
        "remote-branch" -> stringResource(R.string.b22t_restored_remote, result.branch)
        "base" -> stringResource(R.string.b22t_restored_base, result.branch)
        else -> if (result.startedFrom == "branch" || result.startedFrom == "remote-branch") {
            stringResource(R.string.b22t_restored_fresh_from, result.branch, previousBranch ?: result.branch)
        } else {
            stringResource(R.string.b22t_restored_fresh_base, result.branch)
        }
    }
    return if (result.setupStarted) summary + " " + stringResource(R.string.b22t_restored_setup_running) else summary
}

@Composable
private fun restoredLoss(result: ThreadWorktreeRestored, previousBranch: String?): String? = when (result.from) {
    "present" -> null
    "snapshot" -> stringResource(R.string.b22t_restored_loss_ignored)
    "branch" -> stringResource(R.string.b22t_restored_loss_uncommitted)
    "remote-branch" -> stringResource(R.string.b22t_restored_loss_unpushed)
    "base" -> stringResource(R.string.b22t_restored_loss_base)
    else -> if (result.startedFrom == null) stringResource(R.string.b22t_restored_loss_fresh, previousBranch ?: result.branch)
    else stringResource(R.string.b22t_restored_loss_uncommitted)
}

/** The shared look of a notice between the feed and the composer. */
@Composable
internal fun ThreadNoticeCard(modifier: Modifier = Modifier, content: @Composable () -> Unit) {
    val colors = GoatTheme.colors
    Surface(
        shape = RoundedCornerShape(16.dp), color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 4.dp),
    ) {
        Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) { content() }
    }
}

@Composable
internal fun NoticeTitle(text: String) = Text(
    text, style = PendingBodyStyle.copy(fontWeight = FontWeight.SemiBold), color = GoatTheme.colors.foreground,
    modifier = Modifier.semantics { heading() },
)

@Composable
internal fun NoticeText(text: String) = Text(text, style = PendingNoteStyle, color = GoatTheme.colors.foregroundMuted)
