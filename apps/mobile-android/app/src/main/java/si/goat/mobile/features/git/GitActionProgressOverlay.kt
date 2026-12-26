package si.goat.mobile.features.git

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.CheckCircle
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.Warning
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import si.goat.mobile.R
import si.goat.mobile.features.richcontent.RichContentWebLinks
import si.goat.mobile.features.prs.data.PullRequestCoreCalls
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/** RN `GitActionProgressPhase` (state/use-vcs-action-state.ts:87). */
enum class GitActionProgressPhase { IDLE, RUNNING, SUCCESS, ERROR }

/** RN `GitActionProgress` (state/use-vcs-action-state.ts:89-94). */
data class GitActionProgress(
    val phase: GitActionProgressPhase,
    val label: GitText?,
    val description: GitText?,
    val prUrl: String? = null,
    /** What a hook of the running action writes. */
    val detail: GitText? = null,
)

private val IDLE_PROGRESS = GitActionProgress(GitActionProgressPhase.IDLE, null, null)

/** RN `formatElapsedSeconds` (state/use-vcs-action-state.ts:104-109). */
private fun formatElapsedSeconds(startedAtMs: Long?, nowMs: Long): GitText? {
    if (startedAtMs == null) return null
    val elapsed = ((nowMs - startedAtMs) / 1000L).coerceAtLeast(0L)
    return if (elapsed < 2L) null else GitText.Res(R.string.a8_git_progress_running_for, elapsed)
}

/** RN `useGitActionProgress` (state/use-vcs-action-state.ts:112-147): a running action, else the shown result. */
fun gitActionProgressFor(snapshot: GitActionStateStore.Snapshot, ref: GoatThreadRef, nowMs: Long): GitActionProgress {
    val label = snapshot.operationLabels[ref]
    if (label != null) {
        val live = snapshot.operationProgress[ref]
        return GitActionProgress(
            GitActionProgressPhase.RUNNING,
            live?.phase ?: label,
            formatElapsedSeconds(snapshot.operationStartedAtMs[ref], nowMs),
            detail = live?.hookLine,
        )
    }
    val result = snapshot.notifications[ref] ?: return IDLE_PROGRESS
    return GitActionProgress(
        phase = if (result.isError) GitActionProgressPhase.ERROR else GitActionProgressPhase.SUCCESS,
        label = result.title,
        description = result.description,
        prUrl = result.prUrl,
    )
}

/**
 * RN `GitActionProgressOverlay` open label: "Open " plus the change-request short label of the host the URL belongs to
 * (`sourceControlClients.findByChangeRequestUrl`, falling back to the default client's "PR").
 */
fun gitActionProgressOpenLabel(prUrl: String?): GitText? {
    if (prUrl == null) return null
    val kind = if ("gitlab" in prUrl.lowercase()) GitSourceControlProviderKind.GITLAB else GitSourceControlProviderKind.GITHUB
    return GitText.Res(R.string.a8_git_progress_open_cr, changeRequestTerminologyFor(kind).shortLabel)
}

/**
 * RN `GitActionProgressOverlay` (features/threads/GitActionProgressOverlay.tsx) drawn over the thread: the running
 * git action with its elapsed time, then its result. A success hides itself after
 * [GitActionStateStore.RESULT_DISMISS_MS], a failure stays until "Dismiss message".
 */
@Composable
fun GitActionProgressOverlay(ref: GoatThreadRef, prCalls: PullRequestCoreCalls, modifier: Modifier = Modifier) {
    val snapshot by GitActionStateStore.state.collectAsStateWithLifecycle()
    var nowMs by remember { mutableLongStateOf(System.currentTimeMillis()) }
    val running = snapshot.operationLabels[ref] != null
    LaunchedEffect(running) {
        while (running) {
            nowMs = System.currentTimeMillis()
            delay(1_000L)
        }
    }
    val progress = gitActionProgressFor(snapshot, ref, nowMs)
    if (progress.phase == GitActionProgressPhase.IDLE) return
    val navigator = LocalGoatNavigator.current
    val uriHandler = LocalUriHandler.current
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    GitActionProgressToast(
        progress = progress,
        onDismiss = { GitActionStateStore.dismissNotification(ref) },
        onOpenPullRequest = { url ->
            scope.launch {
                val prRoute = resolveThreadPullRequestRoute(prCalls, ref, url)
                if (prRoute != null && navigator.canDraw(prRoute)) {
                    navigator.openPullRequestRoute(prRoute)
                } else {
                    RichContentWebLinks.openBrowserOrSay(context, uriHandler, url)
                }
            }
        },
        modifier = modifier,
    )
}

@Composable
private fun GitActionProgressToast(
    progress: GitActionProgress,
    onDismiss: () -> Unit,
    onOpenPullRequest: (String) -> Unit,
    modifier: Modifier,
) {
    val colors = GoatTheme.colors
    val message = progress.label?.resolve() ?: stringResource(R.string.a8_git_source_control)
    val description = progress.description?.resolve()
    val line = if (description != null) "$message: $description" else message
    val openLabel = gitActionProgressOpenLabel(progress.prUrl)?.resolve()
    Surface(
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        shadowElevation = 6.dp,
        modifier = modifier.fillMaxWidth(),
    ) {
        Row(
            modifier = Modifier.padding(12.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            when (progress.phase) {
                GitActionProgressPhase.RUNNING -> CircularProgressIndicator(
                    modifier = Modifier.size(20.dp),
                    strokeWidth = 2.dp,
                    color = colors.foreground,
                )
                GitActionProgressPhase.ERROR -> Icon(
                    Icons.Rounded.Warning,
                    contentDescription = null,
                    tint = colors.danger,
                    modifier = Modifier.size(20.dp),
                )
                else -> Icon(
                    Icons.Rounded.CheckCircle,
                    contentDescription = null,
                    tint = colors.foreground,
                    modifier = Modifier.size(20.dp),
                )
            }
            Column(
                modifier = Modifier
                    .weight(1f)
                    .semantics { liveRegion = LiveRegionMode.Polite },
            ) {
                Text(
                    text = line,
                    style = MaterialTheme.typography.bodySmall.copy(fontWeight = FontWeight.SemiBold),
                    color = colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                progress.detail?.let { detail ->
                    Text(
                        text = detail.resolve(),
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        // A hook can write many lines a second; only the phase is announced.
                        modifier = Modifier.clearAndSetSemantics {},
                    )
                }
            }
            val url = progress.prUrl
            if (openLabel != null && url != null) {
                TextButton(onClick = { onOpenPullRequest(url) }) {
                    Text(openLabel, color = colors.foreground)
                }
            }
            if (progress.phase == GitActionProgressPhase.ERROR) {
                IconButton(onClick = onDismiss) {
                    Icon(
                        Icons.Rounded.Close,
                        contentDescription = stringResource(R.string.a8_git_dismiss_message),
                        tint = colors.foreground,
                    )
                }
            }
        }
    }
}
