package si.goat.mobile.features.prs.activity

import si.goat.mobile.features.prs.ui.pullRequestTranslator
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import si.goat.mobile.features.prs.ui.PullRequestToolbarClearance
import si.goat.mobile.features.prs.ui.rememberRetained
import si.goat.mobile.features.prs.ui.retainedKey
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.prs.data.PullRequestDetail
import si.goat.mobile.features.prs.data.PullRequestEnvironment
import si.goat.mobile.features.prs.data.PullRequestRoutes
import si.goat.mobile.features.prs.data.PullRequestTarget
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.theme.GoatTheme

/**
 * PR Guide tab body, called inside the detail screen's tab container and pull-to-refresh.
 *
 * Ports:
 * - apps/mobile/src/features/pull-requests/guide/PullRequestGuideScreen.tsx:62-109
 * - apps/mobile/src/features/pull-requests/guide/useReviewGuide.ts:14-61
 */
@Composable
fun PullRequestGuideTab(
    target: PullRequestTarget,
    detail: PullRequestDetail,
    environment: PullRequestEnvironment?,
    coreClient: GoatCoreClient,
    refreshGeneration: Int,
    modifier: Modifier = Modifier,
    header: @Composable () -> Unit = {},
) {
    val scope = rememberCoroutineScope()
    val holder = rememberRetained(retainedKey("PullRequestGuideStateHolder", coreClient, target)) { retainedScope ->
        PullRequestGuideStateHolder(
            target = target,
            environment = environment,
            coreClient = coreClient,
            scope = retainedScope,
        )
    }
    holder.updateEnvironment(environment)

    LaunchedEffect(target, refreshGeneration, environment?.reviewGuidesEnabled) {
        if (environment?.reviewGuidesEnabled == true) {
            holder.load()
        }
    }

    DisposableEffect(holder) {
        holder.setPollingActive(true)
        onDispose { holder.setPollingActive(false) }
    }

    val state by holder.uiState.collectAsStateWithLifecycle()
    val wordWrap by GuideWordWrapPreference.enabled.collectAsStateWithLifecycle()

    PullRequestGuideTabContent(
        target = target,
        state = state,
        wordWrap = wordWrap,
        onRefresh = holder::load,
        onWrite = holder::write,
        onToggleWordWrap = GuideWordWrapPreference::toggle,
        modifier = modifier,
        header = header,
    )
}

@Composable
internal fun PullRequestGuideTabContent(
    target: PullRequestTarget,
    state: PullRequestGuideUiState,
    wordWrap: Boolean,
    onRefresh: () -> Unit,
    onWrite: () -> Unit,
    onToggleWordWrap: () -> Unit,
    modifier: Modifier = Modifier,
    header: @Composable () -> Unit = {},
) {
    val tr = pullRequestTranslator()
    val navigator = LocalGoatNavigator.current
    val derived = state.derived
    val guide = derived.guide
    val canRewriteInMenu = state.canWrite &&
        !state.running &&
        !derived.stale &&
        state.startError == null &&
        state.error == null

    LazyColumn(
        modifier = modifier.fillMaxSize(),
        contentPadding = PaddingValues(start = 16.dp, end = 16.dp, top = 12.dp, bottom = PullRequestToolbarClearance),
        verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        // Overview puts 20dp between its header and the first section; match it.
        item(key = "tab-header") { Box(Modifier.padding(bottom = 4.dp)) { header() } }
        if (!state.enabled) {
            item(key = "guide:disabled") {
                Text(
                    text = tr("Review guides are disabled for this server."),
                    style = MaterialTheme.typography.bodyMedium,
                    color = GoatTheme.colors.foregroundMuted,
                    modifier = Modifier.padding(vertical = 8.dp),
                )
            }
        } else {
            if (state.notice.kind != GuideNoticeKind.READY) {
                item(key = "guide:notice") {
                    GuideNoticeCard(
                        state = state,
                        onRefresh = onRefresh,
                        onWrite = onWrite,
                    )
                }
            }
            if (guide != null) {
                item(key = "guide:outline:${guide.headSha}:${guide.generatedAt}") {
                    GuideOutlineSection(
                        guide = guide,
                        wordWrap = wordWrap,
                        canOpenStop = { pos ->
                            navigator.canDraw(
                                PullRequestRoutes.guideStop(target, pos, guide.headSha, guide.generatedAt),
                            )
                        },
                        onOpenStop = { pos ->
                            val route = PullRequestRoutes.guideStop(target, pos, guide.headSha, guide.generatedAt)
                            if (navigator.canDraw(route)) {
                                navigator.push(route)
                            }
                        },
                        onToggleWordWrap = onToggleWordWrap,
                        onRewrite = if (canRewriteInMenu) onWrite else null,
                    )
                }
            }
        }
    }
}
