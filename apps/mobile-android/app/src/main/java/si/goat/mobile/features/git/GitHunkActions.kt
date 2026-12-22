package si.goat.mobile.features.git

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import java.util.Locale
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import org.json.JSONObject
import si.goat.mobile.R
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.designsystem.components.GoatFeedbackBanner
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.DiffFileDetail
import si.goat.mobile.features.devtools.DiffFileStatus
import si.goat.mobile.features.devtools.DiffHunkItem
import si.goat.mobile.features.devtools.DiffScope
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevParsers
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevSurfaces
import si.goat.mobile.features.liveview.LiveViewHostRpc

/**
 * The hunk actions a file offers in a scope (WEB changes/hunkActions.ts fileHunkActions). The working tree can stage
 * or revert, the index can unstage; other scopes compare snapshots. Only an edited file has a hunk git can apply on
 * its own, and a truncated diff may not show the hunk it would change.
 */
internal fun hunkActionsFor(scope: DiffScope, detail: DiffFileDetail): List<GitApplyPatchAction> {
    val file = detail.summary
    if (file.status != DiffFileStatus.MODIFIED || file.isBinary || file.isTruncated || detail.truncationReason != null) return emptyList()
    return when (scope) {
        DiffScope.WORKING_TREE -> listOf(GitApplyPatchAction.STAGE, GitApplyPatchAction.REVERT)
        DiffScope.STAGED -> listOf(GitApplyPatchAction.UNSTAGE)
        else -> emptyList()
    }
}

/** The action that undoes this one with the same patch. */
internal val GitApplyPatchAction.inverse: GitApplyPatchAction
    get() = when (this) {
        GitApplyPatchAction.STAGE -> GitApplyPatchAction.UNSTAGE
        GitApplyPatchAction.UNSTAGE -> GitApplyPatchAction.STAGE
        GitApplyPatchAction.REVERT -> GitApplyPatchAction.REAPPLY
        GitApplyPatchAction.REAPPLY -> GitApplyPatchAction.REVERT
    }

/** EN/KO copy for hunk actions. */
internal object GitHunkStrings {
    private fun pick(locale: Locale, ko: String, en: String) = if (GitInitPatchStrings.isKorean(locale)) ko else en

    fun done(action: GitApplyPatchAction, locale: Locale): String = when (action) {
        GitApplyPatchAction.STAGE -> pick(locale, "변경 부분을 스테이지했어요", "Hunk staged")
        GitApplyPatchAction.UNSTAGE -> pick(locale, "스테이지를 해제했어요", "Hunk unstaged")
        GitApplyPatchAction.REVERT -> pick(locale, "변경 부분을 되돌렸어요", "Hunk reverted")
        GitApplyPatchAction.REAPPLY -> pick(locale, "변경 부분을 다시 적용했어요", "Hunk reapplied")
    }

    fun undo(locale: Locale) = pick(locale, "실행 취소", "Undo")
    fun revertTitle(locale: Locale) = pick(locale, "이 변경 부분을 되돌릴까요?", "Revert this hunk?")
    fun revertBody(locale: Locale) =
        pick(locale, "작업 폴더의 파일에서 이 변경이 사라집니다.", "This removes the change from the file in the working folder.")
    fun revertConfirm(locale: Locale) = pick(locale, "되돌리기", "Revert")
    fun stale(locale: Locale) = pick(
        locale,
        "이미 적용됐거나 파일이 바뀌어서 이번에는 아무것도 적용하지 않았어요. 새로 읽은 변경 내용을 확인해 주세요.",
        "This hunk is already applied or the file changed, so nothing was applied. Check the refreshed diff.",
    )
    fun unsupported(locale: Locale) = pick(locale, "이 변경 부분은 따로 적용할 수 없어요.", "This hunk cannot be applied on its own.")
}

internal data class GitHunkRequest(val action: GitApplyPatchAction, val scope: DiffScope, val path: String, val hunk: DiffHunkItem)

internal data class GitHunkNotice(
    val message: (Locale) -> String,
    val isError: Boolean = false,
    val undo: Pair<GitApplyPatchAction, String>? = null,
)

internal data class GitHunkUiState(
    val isBusy: Boolean = false,
    val pendingRevert: GitHunkRequest? = null,
    val notice: GitHunkNotice? = null,
)

/** Applies one displayed hunk to the index or working tree (WEB changes/HunkActionsMenu.tsx). */
internal class GitHunkActionController(
    private val calls: GitInitPatchHostCalls,
    private val rpc: LiveViewHostRpc,
    private val coreClient: GoatCoreClient,
    private val environmentId: String,
    private val threadId: String,
    private val scope: CoroutineScope,
    private val onApplied: () -> Unit,
) {
    private val _uiState = MutableStateFlow(GitHunkUiState())
    val uiState: StateFlow<GitHunkUiState> = _uiState.asStateFlow()

    /** Runs [request]; a revert waits for [confirmRevert] because it removes work from the file. */
    fun request(request: GitHunkRequest) {
        if (_uiState.value.isBusy) return
        if (request.action == GitApplyPatchAction.REVERT) _uiState.update { it.copy(pendingRevert = request) } else run(request)
    }

    fun confirmRevert() {
        val request = _uiState.value.pendingRevert ?: return
        _uiState.update { it.copy(pendingRevert = null) }
        run(request)
    }

    fun cancelRevert() = _uiState.update { it.copy(pendingRevert = null) }

    fun dismissNotice() = _uiState.update { it.copy(notice = null) }

    fun undo() {
        val (action, patch) = _uiState.value.notice?.undo ?: return
        launchExclusive { apply(action, patch, undoable = false) }
    }

    private fun run(request: GitHunkRequest) = launchExclusive {
        when (val contents = readCurrentContents(request.scope, request.path)) {
            is CoreValueResult.Failure -> showError { contents.message }
            is CoreValueResult.Success -> {
                val (old, new) = contents.value
                when (val built = GitHunkPatchBuilder.build(request.path, request.hunk, old, new)) {
                    is GitHunkPatch.Ready -> apply(request.action, built.patch, undoable = true)
                    GitHunkPatch.Unsupported -> showError(GitHunkStrings::unsupported)
                    GitHunkPatch.Stale -> {
                        showError(GitHunkStrings::stale)
                        onApplied()
                    }
                }
            }
        }
    }

    private fun launchExclusive(block: suspend () -> Unit) {
        if (_uiState.value.isBusy) return
        _uiState.update { it.copy(isBusy = true, notice = null) }
        scope.launch {
            try {
                block()
            } finally {
                _uiState.update { it.copy(isBusy = false) }
            }
        }
    }

    private suspend fun apply(action: GitApplyPatchAction, patch: String, undoable: Boolean) {
        when (val result = calls.gitApplyPatch(environmentId, threadId, patch, action)) {
            is CoreValueResult.Success -> {
                val notice = GitHunkNotice({ GitHunkStrings.done(action, it) }, undo = if (undoable) action.inverse to patch else null)
                _uiState.update { it.copy(notice = notice) }
                onApplied()
            }
            is CoreValueResult.Failure -> if (result.errorCode == PATCH_CONFLICT) {
                showError(GitHunkStrings::stale)
                onApplied()
            } else {
                showError { result.message }
            }
        }
    }

    private fun showError(message: (Locale) -> String) =
        _uiState.update { it.copy(notice = GitHunkNotice(message, isError = true)) }

    /**
     * Both sides of the file as they are now. A diff names two fixed snapshots, so the scope is compared again first;
     * reading the range on screen would always return the text on screen.
     */
    private suspend fun readCurrentContents(diffScope: DiffScope, path: String): CoreValueResult<Pair<String, String>> {
        val (targetEnv, rawThreadId) = decodeGitSubscriptionThread(environmentId, threadId)
        val (transportEnv, machineRef) = resolveGitSubscriptionRoute(coreClient, targetEnv)
        fun params() = JSONObject().put("threadId", rawThreadId).apply { machineRef?.let { put("machine", JSONObject(it.toString())) } }
        val wireScope = if (diffScope == DiffScope.STAGED) "staged" else "uncommitted"
        val diff = when (
            val res = rpc.performLiveViewRpc(
                transportEnv, LiveGoatCoreClientDevSurfaces.METHOD_VCS_DIFF, params().put("scope", wireScope), null,
            )
        ) {
            is CoreValueResult.Failure -> return res
            is CoreValueResult.Success -> LiveGoatCoreClientDevParsers.parseDiffSnapshot(res.value, diffScope)
        }
        val from = diff.fromCommit
        val to = diff.toCommit
        if (from == null || to == null) {
            // No range to read, so the host has something to say about the folder itself.
            diff.message?.let { return CoreValueResult.Failure(it) }
        }
        if (from == null || to == null || diff.files.none { it.path == path }) return CoreValueResult.Success("" to "")
        val request = params().put("from", from).put("to", to).put("oldPath", path).put("newPath", path).put("changeType", "change")
        return when (
            val res = rpc.performLiveViewRpc(transportEnv, LiveGoatCoreClientDevSurfaces.METHOD_VCS_DIFF_FILE_CONTENTS, request, null)
        ) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> {
                val root = runCatching { JSONObject(res.value) }.getOrNull() ?: JSONObject()
                val contents = root.optJSONObject("contents") ?: root
                fun side(key: String) = if (contents.isNull(key)) "" else contents.optString(key)
                CoreValueResult.Success(side("oldContents") to side("newContents"))
            }
        }
    }

    private companion object {
        /** The host's code for a patch that does not apply; its finer reason does not reach the app. */
        const val PATCH_CONFLICT = "conflict"
    }
}

/** The controller for a thread's diff, or null when this client or thread cannot change files. */
@Composable
internal fun rememberGitHunkActions(
    coreClient: GoatCoreClient,
    environmentId: String?,
    threadId: String?,
    onApplied: () -> Unit,
): GitHunkActionController? {
    val scope = rememberCoroutineScope()
    val latestOnApplied by rememberUpdatedState(onApplied)
    return remember(coreClient, environmentId, threadId) {
        val calls = gitInitPatchCallsFor(coreClient)
        val rpc = coreClient as? LiveViewHostRpc
        if (calls == null || rpc == null || environmentId.isNullOrBlank() || threadId.isNullOrBlank()) {
            null
        } else {
            GitHunkActionController(calls, rpc, coreClient, environmentId, threadId, scope) { latestOnApplied() }
        }
    }
}

/** The result of the last hunk action, with Undo, and the question before a revert. */
@Composable
internal fun GitHunkFeedback(controller: GitHunkActionController, state: GitHunkUiState, modifier: Modifier = Modifier) {
    val locale = currentLocale()
    state.notice?.let { notice ->
        GoatFeedbackBanner(
            message = notice.message(locale),
            isDanger = notice.isError,
            actionLabel = notice.undo?.let { GitHunkStrings.undo(locale) },
            onAction = notice.undo?.let { controller::undo },
            onDismiss = controller::dismissNotice,
            modifier = modifier,
        )
    }
    if (state.pendingRevert != null) {
        val colors = GoatTheme.colors
        AlertDialog(
            onDismissRequest = controller::cancelRevert,
            containerColor = colors.card,
            title = { Text(GitHunkStrings.revertTitle(locale), style = MaterialTheme.typography.titleMedium, color = colors.foreground) },
            text = { Text(GitHunkStrings.revertBody(locale), style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted) },
            confirmButton = {
                TextButton(onClick = controller::confirmRevert) { Text(GitHunkStrings.revertConfirm(locale), color = colors.danger) }
            },
            dismissButton = {
                TextButton(onClick = controller::cancelRevert) { Text(stringResource(R.string.action_cancel), color = colors.foregroundMuted) }
            },
        )
    }
}

/** The action buttons between a hunk's header and its lines, inside the hunk's side borders. */
@Composable
internal fun GitHunkActionRow(actions: List<GitApplyPatchAction>, isBusy: Boolean, onAction: (GitApplyPatchAction) -> Unit) {
    val colors = GoatTheme.colors
    GitPatchActionBar(
        actions = actions,
        isBusy = isBusy,
        onAction = onAction,
        modifier = Modifier
            .fillMaxWidth()
            .background(colors.diffHunkSurface)
            .drawWithContent {
                drawContent()
                val stroke = GoatTokens.BorderWidth.toPx()
                for (x in listOf(stroke / 2f, size.width - stroke / 2f)) {
                    drawLine(colors.border, Offset(x, 0f), Offset(x, size.height), strokeWidth = stroke)
                }
            }
            .padding(horizontal = 10.dp, vertical = 4.dp),
    )
}

@Composable
private fun currentLocale(): Locale {
    val locales = LocalConfiguration.current.locales
    return if (locales.isEmpty) Locale.getDefault() else locales[0]
}
