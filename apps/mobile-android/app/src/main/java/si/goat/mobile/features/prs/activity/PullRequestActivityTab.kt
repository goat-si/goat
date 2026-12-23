package si.goat.mobile.features.prs.activity

import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.features.prs.data.locate
import si.goat.mobile.features.prs.data.PullRequestRoutes
import si.goat.mobile.features.prs.data.PullRequestAnchorTarget
import si.goat.mobile.features.prs.data.PullRequestAnchor
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.lazy.LazyListState
import si.goat.mobile.features.prs.ui.pullRequestTranslator
import androidx.compose.foundation.clickable
import si.goat.mobile.features.prs.ui.PullRequestToolbarClearance
import si.goat.mobile.features.prs.ui.rememberRetained
import si.goat.mobile.features.prs.ui.retainedKey
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.ArrowDownward
import androidx.compose.material.icons.rounded.ArrowUpward
import androidx.compose.material.icons.rounded.FilterList
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.prs.data.ChangeRequestTerminology
import si.goat.mobile.features.prs.data.PullRequestComment
import si.goat.mobile.features.prs.data.PullRequestDetail
import si.goat.mobile.features.prs.data.PullRequestEnvironment
import si.goat.mobile.features.prs.data.PullRequestPermissions
import si.goat.mobile.features.prs.data.PullRequestReaction
import si.goat.mobile.features.prs.data.PullRequestReactionContent
import si.goat.mobile.features.prs.data.PullRequestTarget
import si.goat.mobile.features.prs.detail.forgeLocale
import si.goat.mobile.features.prs.ui.PullRequestMenu
import si.goat.mobile.features.prs.ui.PullRequestMenuItem
import si.goat.mobile.designsystem.theme.GoatTheme

/**
 * PR Activity tab body, called inside the detail screen's tab container and pull-to-refresh.
 *
 * Ports:
 * - apps/mobile/src/features/pull-requests/PullRequestRouteScreen.tsx:373-387, 639-785
 * - apps/mobile/src/features/pull-requests/PullRequestActivityFilters.tsx:1-91
 * - apps/mobile/src/features/pull-requests/usePullRequestActivityRows.tsx:1-54
 */
@Composable
fun PullRequestActivityTab(
    target: PullRequestTarget,
    detail: PullRequestDetail,
    environment: PullRequestEnvironment?,
    coreClient: GoatCoreClient,
    refreshGeneration: Int,
    modifier: Modifier = Modifier,
    header: @Composable () -> Unit = {},
    /** What a tapped address asked to see here; [onLinkShown] once it is on screen, or is not there. */
    linkAnchor: PullRequestAnchor? = null,
    onLinkShown: () -> Unit = {},
) {
    val scope = rememberCoroutineScope()
    val holder = rememberRetained(retainedKey("PullRequestActivityStateHolder", coreClient, target)) { retainedScope ->
        PullRequestActivityStateHolder(
            target = target,
            detail = detail,
            environment = environment,
            coreClient = coreClient,
            scope = retainedScope,
        )
    }
    holder.updateContext(detail, environment)

    LaunchedEffect(target, refreshGeneration) {
        holder.load()
    }

    val state by holder.uiState.collectAsStateWithLifecycle()
    val permissions = holder.permissions
    val locale = forgeLocale()
    val navigator = LocalGoatNavigator.current
    val listState = rememberLazyListState()
    LaunchedEffect(linkAnchor, state.activity, state.pending) {
        when (linkAnchor) {
            PullRequestAnchor.Commits -> {
                holder.setFilter(holder.uiState.value.filter.copy(kind = ActivityFilterKind.COMMITS))
                onLinkShown()
            }
            is PullRequestAnchor.Timeline -> {
                val activity = state.activity
                if (activity == null) {
                    if (!state.pending) onLinkShown()
                    return@LaunchedEffect
                }
                when (val place = activity.locate(linkAnchor.anchor)) {
                    is PullRequestAnchorTarget.Discussion -> {
                        val discussion = PullRequestRoutes.discussion(target, place.threadId)
                        if (navigator.canDraw(discussion)) navigator.push(discussion)
                    }
                    is PullRequestAnchorTarget.Comment -> {
                        val row = holder.showComment(place.commentId)
                        if (row >= 0) listState.scrollToItem(row + if (holder.uiState.value.showsStatus) 3 else 2)
                    }
                    null -> Unit
                }
                onLinkShown()
            }
            else -> Unit
        }
    }
    val terminology = remember(detail.provider) { ChangeRequestTerminology.forProvider(detail.provider) }

    PullRequestActivityTabContent(
        target = target,
        state = state,
        permissions = permissions,
        terminology = terminology,
        onFilterChange = holder::setFilter,
        displayedReactions = holder::displayedReactions,
        onToggleReaction = holder::toggleReaction,
        onDismissReactionError = holder::dismissReactionError,
        onDismissReview = { id, reason -> holder.dismissReview(id, reason, locale) },
        modifier = modifier,
        header = header,
        listState = listState,
    )
}

@Composable
internal fun PullRequestActivityTabContent(
    target: PullRequestTarget,
    state: PullRequestActivityUiState,
    permissions: PullRequestPermissions,
    terminology: ChangeRequestTerminology,
    onFilterChange: (ActivityFilter) -> Unit,
    displayedReactions: (String?, List<PullRequestReaction>) -> List<PullRequestReaction>,
    onToggleReaction: (String?, PullRequestReactionContent, Boolean) -> Unit,
    onDismissReactionError: () -> Unit,
    modifier: Modifier = Modifier,
    header: @Composable () -> Unit = {},
    onDismissReview: (String, String) -> Unit = { _, _ -> },
    listState: LazyListState = rememberLazyListState(),
) {
    val tr = pullRequestTranslator()
    var dismissing by remember(target) { mutableStateOf<PullRequestComment?>(null) }
    dismissing?.let { review ->
        DismissReviewDialog(
            author = review.author?.login.orEmpty(),
            onConfirm = { reason ->
                dismissing = null
                onDismissReview(review.id, reason)
            },
            onDismiss = { dismissing = null },
        )
    }
    PullRequestReactionErrorDialog(
        title = state.reactionErrorTitle,
        detail = state.reactionErrorDetail,
        onDismiss = onDismissReactionError,
    )

    LazyColumn(
        state = listState,
        modifier = modifier.fillMaxSize(),
        contentPadding = PaddingValues(start = 16.dp, end = 16.dp, top = 12.dp, bottom = PullRequestToolbarClearance),
    ) {
        // Overview puts 20dp between its header and the first section; match it.
        item(key = "tab-header") { Box(Modifier.padding(bottom = 20.dp)) { header() } }
        item(key = "activity:filters") {
            PullRequestActivityFiltersBar(
                value = state.filter,
                onChange = onFilterChange,
                hiddenCount = state.hiddenCount,
            )
        }
        if (state.showsStatus) {
            item(key = "activity:status") {
                PullRequestReadStatus(
                    pending = state.pending,
                    error = state.error,
                    unavailable = state.unavailable,
                    terminology = terminology,
                )
            }
        }
        items(items = state.rows, key = { it.key }) { row ->
            when (row) {
                is TimelineRowItem.Comment -> TimelineCommentRow(
                    target = target,
                    comment = row.comment,
                    reactions = displayedReactions(row.comment.id, row.comment.reactions),
                    permissions = permissions,
                    onToggleReaction = { content, reacted -> onToggleReaction(row.comment.id, content, reacted) },
                    onDismissReview = if (state.dismissingReviewId == null && permissions.canDismissReview(row.comment)) {
                        { dismissing = row.comment }
                    } else {
                        null
                    },
                )
                is TimelineRowItem.Discussion -> TimelineDiscussionRow(
                    target = target,
                    thread = row.thread,
                )
                is TimelineRowItem.Commit -> TimelineCommitRow(
                    target = target,
                    commit = row.commit,
                )
                TimelineRowItem.Truncated -> Text(
                    text = tr("More activity is available on the provider."),
                    style = MaterialTheme.typography.bodySmall,
                    color = GoatTheme.colors.foregroundMuted,
                    modifier = Modifier.padding(vertical = 12.dp),
                )
                TimelineRowItem.Empty -> Text(
                    text = tr("No activity matches these filters."),
                    style = MaterialTheme.typography.bodyMedium,
                    color = GoatTheme.colors.foregroundMuted,
                    modifier = Modifier.padding(vertical = 24.dp),
                )
            }
        }
    }
}

/** RN PullRequestActivityFilters.tsx:7-91. */
@Composable
internal fun PullRequestActivityFiltersBar(
    value: ActivityFilter,
    onChange: (ActivityFilter) -> Unit,
    hiddenCount: Int,
    modifier: Modifier = Modifier,
) {
    val tr = pullRequestTranslator()
    val colors = GoatTheme.colors
    var kindMenuOpen by remember { mutableStateOf(false) }
    var filterMenuOpen by remember { mutableStateOf(false) }

    Row(
        modifier = modifier
            .fillMaxWidth()
            .padding(bottom = 12.dp),
        horizontalArrangement = Arrangement.SpaceBetween,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box {
            Row(
                modifier = Modifier
                    .heightIn(min = 44.dp)
                    .semantics(mergeDescendants = true) {
                        contentDescription = tr("Activity type, ${value.kind.label}")
                    }
                    .clickable(role = Role.Button) { kindMenuOpen = true }
                    .padding(end = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                Text(
                    text = tr(value.kind.label),
                    style = MaterialTheme.typography.titleMedium,
                    color = colors.foreground,
                )
                Icon(
                    imageVector = Icons.Rounded.KeyboardArrowDown,
                    contentDescription = null,
                    tint = colors.foregroundMuted,
                    modifier = Modifier.size(18.dp),
                )
            }
            PullRequestMenu(
                expanded = kindMenuOpen,
                items = ActivityFilterKind.entries.map { kind ->
                    PullRequestMenuItem(
                        id = kind.id,
                        title = tr(kind.label),
                        checked = value.kind == kind,
                    )
                },
                onDismiss = { kindMenuOpen = false },
                onSelect = { item ->
                    kindMenuOpen = false
                    ActivityFilterKind.entries.firstOrNull { it.id == item.id }?.let { chosen ->
                        onChange(value.copy(kind = chosen))
                    }
                },
            )
        }

        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Box {
                Row(
                    modifier = Modifier
                        .heightIn(min = 44.dp)
                        .semantics(mergeDescendants = true) {
                            contentDescription = tr("Filter activity, $hiddenCount hidden")
                        }
                        .clickable(role = Role.Button) { filterMenuOpen = true }
                        .padding(horizontal = 4.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    if (hiddenCount > 0) {
                        Text(
                            text = tr("$hiddenCount hidden"),
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.foregroundMuted,
                        )
                    }
                    Icon(
                        imageVector = Icons.Rounded.FilterList,
                        contentDescription = null,
                        tint = colors.foregroundMuted,
                        modifier = Modifier.size(18.dp),
                    )
                }
                PullRequestMenu(
                    expanded = filterMenuOpen,
                    items = listOf(
                        PullRequestMenuItem(id = "bots", title = tr("Bot comments"), checked = value.bots),
                        PullRequestMenuItem(
                            id = "resolved",
                            title = tr("Resolved or dismissed"),
                            checked = value.resolved,
                        ),
                    ),
                    onDismiss = { filterMenuOpen = false },
                    onSelect = { item ->
                        filterMenuOpen = false
                        when (item.id) {
                            "bots" -> onChange(value.copy(bots = !value.bots))
                            "resolved" -> onChange(value.copy(resolved = !value.resolved))
                        }
                    },
                )
            }

            Row(
                modifier = Modifier
                    .heightIn(min = 44.dp)
                    .semantics(mergeDescendants = true) {
                        contentDescription = if (value.newestFirst) tr("Newest first") else tr("Oldest first")
                    }
                    .clickable(role = Role.Button) {
                        onChange(value.copy(newestFirst = !value.newestFirst))
                    }
                    .padding(horizontal = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                Icon(
                    imageVector = if (value.newestFirst) Icons.Rounded.ArrowDownward else Icons.Rounded.ArrowUpward,
                    contentDescription = null,
                    tint = colors.foregroundMuted,
                    modifier = Modifier.size(18.dp),
                )
                Text(
                    text = if (value.newestFirst) tr("Newest") else tr("Oldest"),
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                )
            }
        }
    }
}
