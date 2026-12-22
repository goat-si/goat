package si.goat.mobile.features.issues

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.ErrorOutline
import androidx.compose.material.icons.rounded.Inbox
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import java.util.Locale
import si.goat.mobile.designsystem.components.GoatFeedbackBanner
import si.goat.mobile.designsystem.components.GoatHairline
import si.goat.mobile.designsystem.components.GoatLoadingSkeleton
import si.goat.mobile.designsystem.components.GoatStateCard
import si.goat.mobile.designsystem.theme.GoatTheme

/**
 * GOAT 2 Recessed Precision Forge Issues screen (list + detail + comment + create).
 * Neutral surfaces, 0.5dp hairlines, monochrome controls, semantic color only in status/label badges.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun IssuesScreen(
    viewModel: IssuesViewModel,
    onNavigateBack: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val config = LocalConfiguration.current
    val locale = remember(config) {
        if (!config.locales.isEmpty) config.locales[0] ?: Locale.getDefault() else Locale.getDefault()
    }
    var showCreateSheet by remember { mutableStateOf(false) }

    LaunchedEffect(viewModel) {
        if (state.items.isEmpty() && !state.isLoading && state.errorMessage == null) {
            viewModel.loadIssues()
        }
    }

    val detail = state.selectedDetail
    if (detail != null || state.isLoadingDetail || state.detailErrorMessage != null) {
        IssueDetailScreen(
            state = state,
            locale = locale,
            onNavigateBack = viewModel::closeDetail,
            onLoadOlderComments = viewModel::loadOlderComments,
            onPostComment = { body, clear -> viewModel.postComment(body, clear) },
            onToggleState = viewModel::toggleIssueState,
            onDismissBanner = viewModel::dismissBanner,
            modifier = modifier,
        )
        return
    }

    val colors = GoatTheme.colors
    Column(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen)
            .statusBarsPadding()
            .navigationBarsPadding(),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = 56.dp)
                .padding(horizontal = 8.dp, vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            IconButton(onClick = onNavigateBack) {
                Icon(
                    imageVector = Icons.AutoMirrored.Rounded.ArrowBack,
                    contentDescription = IssuesStrings.backContentDescription(locale),
                    tint = colors.foreground,
                )
            }
            Text(
                text = IssuesStrings.title(locale),
                style = MaterialTheme.typography.titleMedium.copy(fontWeight = FontWeight.SemiBold),
                color = colors.foreground,
                modifier = Modifier
                    .weight(1f)
                    .semantics { heading() },
            )
            IconButton(onClick = viewModel::loadIssues) {
                Icon(Icons.Rounded.Refresh, contentDescription = IssuesStrings.refresh(locale), tint = colors.foregroundMuted)
            }
            IconButton(onClick = { showCreateSheet = true }) {
                Icon(Icons.Rounded.Add, contentDescription = IssuesStrings.newIssue(locale), tint = colors.foreground)
            }
        }
        GoatHairline()

        OutlinedTextField(
            value = state.query,
            onValueChange = viewModel::updateQuery,
            placeholder = { Text(IssuesStrings.searchPlaceholder(locale), color = colors.foregroundMuted) },
            singleLine = true,
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp, vertical = 10.dp),
            trailingIcon = {
                TextButton(onClick = viewModel::loadIssues) {
                    Text(IssuesStrings.refresh(locale), color = colors.foreground)
                }
            },
        )

        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp, vertical = 2.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            FilterChip(
                selected = state.stateFilter == IssueState.OPEN,
                onClick = { viewModel.selectStateFilter(IssueState.OPEN) },
                label = { Text(IssuesStrings.stateOpen(locale)) },
            )
            FilterChip(
                selected = state.stateFilter == IssueState.CLOSED,
                onClick = { viewModel.selectStateFilter(IssueState.CLOSED) },
                label = { Text(IssuesStrings.stateClosed(locale)) },
            )
            FilterChip(
                selected = state.assignedToMe,
                onClick = viewModel::toggleAssignedToMe,
                label = { Text(IssuesStrings.assignedToMe(locale)) },
            )
        }

        state.bannerMessage?.let { msg ->
            GoatFeedbackBanner(
                message = msg,
                isDanger = true,
                onDismiss = viewModel::dismissBanner,
                modifier = Modifier.padding(horizontal = 16.dp, vertical = 6.dp),
            )
        }

        when {
            state.isLoading && state.items.isEmpty() -> {
                GoatLoadingSkeleton(label = IssuesStrings.loading(locale), rowCount = 4)
            }
            state.errorMessage != null && state.items.isEmpty() -> {
                Box(modifier = Modifier.fillMaxSize().padding(16.dp), contentAlignment = Alignment.Center) {
                    GoatStateCard(
                        icon = Icons.Rounded.ErrorOutline,
                        headline = IssuesStrings.title(locale),
                        detail = state.errorMessage.orEmpty(),
                        primaryLabel = IssuesStrings.retry(locale),
                        onPrimaryClick = viewModel::loadIssues,
                    )
                }
            }
            state.items.isEmpty() -> {
                Box(modifier = Modifier.fillMaxSize().padding(16.dp), contentAlignment = Alignment.Center) {
                    GoatStateCard(
                        icon = Icons.Rounded.Inbox,
                        headline = IssuesStrings.emptyTitle(state.stateFilter, locale),
                        detail = IssuesStrings.emptySubtitle(locale),
                        primaryLabel = IssuesStrings.newIssue(locale),
                        onPrimaryClick = { showCreateSheet = true },
                    )
                }
            }
            else -> {
                LazyColumn(
                    modifier = Modifier.fillMaxSize(),
                    contentPadding = PaddingValues(16.dp),
                    verticalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    items(state.items, key = { "${it.repository}#${it.number}" }) { item ->
                        IssueRowCard(item = item, locale = locale, onClick = { viewModel.openIssue(item.ref) })
                    }
                    if (state.hasMore) {
                        item(key = "load-more") {
                            Box(modifier = Modifier.fillMaxWidth().padding(vertical = 8.dp), contentAlignment = Alignment.Center) {
                                OutlinedButton(
                                    onClick = viewModel::loadMoreIssues,
                                    enabled = !state.isLoadingMore,
                                ) {
                                    Text(if (state.isLoadingMore) IssuesStrings.loading(locale) else IssuesStrings.loadMore(locale))
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    if (showCreateSheet) {
        IssueCreateModalSheet(
            locale = locale,
            isSubmitting = state.isSubmittingWrite,
            onDismiss = { showCreateSheet = false },
            onSubmit = { title, body ->
                viewModel.createIssue(title, body) { showCreateSheet = false }
            },
        )
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun IssueRowCard(
    item: IssueListItem,
    locale: Locale,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    Surface(
        shape = RoundedCornerShape(14.dp),
        color = colors.card,
        border = BorderStroke(0.5.dp, colors.border),
        modifier = Modifier
            .fillMaxWidth()
            .clickable(onClick = onClick),
    ) {
        Column(modifier = Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                IssueStateBadge(state = item.state, locale = locale)
                Text(
                    text = "#${item.number}",
                    style = MaterialTheme.typography.labelMedium,
                    color = colors.foregroundMuted,
                )
                Spacer(Modifier.weight(1f))
                if (item.commentCount > 0) {
                    Text(
                        text = IssuesStrings.commentCount(item.commentCount, locale),
                        style = MaterialTheme.typography.labelSmall,
                        color = colors.foregroundMuted,
                    )
                }
            }
            Text(
                text = item.title,
                style = MaterialTheme.typography.bodyMedium.copy(fontWeight = FontWeight.SemiBold),
                color = colors.foreground,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
            )
            if (item.labels.isNotEmpty()) {
                FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    item.labels.take(5).forEach { label ->
                        IssueLabelPill(label)
                    }
                }
            }
            item.author?.let { author ->
                Text(
                    text = "@${author.login}",
                    style = MaterialTheme.typography.labelSmall,
                    color = colors.foregroundMuted,
                )
            }
        }
    }
}

@Composable
private fun IssueDetailScreen(
    state: IssuesUiState,
    locale: Locale,
    onNavigateBack: () -> Unit,
    onLoadOlderComments: () -> Unit,
    onPostComment: (String, () -> Unit) -> Unit,
    onToggleState: () -> Unit,
    onDismissBanner: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    var commentDraft by remember { mutableStateOf("") }
    val detail = state.selectedDetail

    Column(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen)
            .statusBarsPadding()
            .navigationBarsPadding(),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = 56.dp)
                .padding(horizontal = 8.dp, vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            IconButton(onClick = onNavigateBack) {
                Icon(
                    imageVector = Icons.AutoMirrored.Rounded.ArrowBack,
                    contentDescription = IssuesStrings.backContentDescription(locale),
                    tint = colors.foreground,
                )
            }
            Text(
                text = detail?.let { "#${it.number}" } ?: IssuesStrings.title(locale),
                style = MaterialTheme.typography.titleMedium.copy(fontWeight = FontWeight.SemiBold),
                color = colors.foreground,
                modifier = Modifier.weight(1f).semantics { heading() },
            )
            if (detail != null) {
                val canToggle = if (detail.state == IssueState.OPEN) {
                    state.capabilities?.close != false
                } else {
                    state.capabilities?.reopen != false
                }
                TextButton(onClick = onToggleState, enabled = canToggle && !state.isSubmittingWrite) {
                    Text(
                        text = if (detail.state == IssueState.OPEN) IssuesStrings.closeIssue(locale) else IssuesStrings.reopenIssue(locale),
                        color = colors.foreground,
                    )
                }
            }
        }
        GoatHairline()

        state.bannerMessage?.let { msg ->
            GoatFeedbackBanner(
                message = msg,
                isDanger = true,
                onDismiss = onDismissBanner,
                modifier = Modifier.padding(horizontal = 16.dp, vertical = 6.dp),
            )
        }

        when {
            state.isLoadingDetail && detail == null -> {
                GoatLoadingSkeleton(label = IssuesStrings.loading(locale), rowCount = 3)
            }
            state.detailErrorMessage != null && detail == null -> {
                Box(modifier = Modifier.fillMaxSize().padding(16.dp), contentAlignment = Alignment.Center) {
                    GoatStateCard(
                        icon = Icons.Rounded.ErrorOutline,
                        headline = IssuesStrings.title(locale),
                        detail = state.detailErrorMessage,
                        primaryLabel = IssuesStrings.backContentDescription(locale),
                        onPrimaryClick = onNavigateBack,
                    )
                }
            }
            detail != null -> {
                LazyColumn(
                    modifier = Modifier.weight(1f).fillMaxWidth(),
                    contentPadding = PaddingValues(16.dp),
                    verticalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    item(key = "header") {
                        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                            IssueStateBadge(state = detail.state, locale = locale)
                            Text(
                                text = detail.title,
                                style = MaterialTheme.typography.titleMedium.copy(fontWeight = FontWeight.SemiBold),
                                color = colors.foreground,
                            )
                            Surface(
                                shape = RoundedCornerShape(12.dp),
                                color = colors.card,
                                border = BorderStroke(0.5.dp, colors.border),
                                modifier = Modifier.fillMaxWidth(),
                            ) {
                                Text(
                                    text = detail.body.ifBlank { IssuesStrings.noDescription(locale) },
                                    style = MaterialTheme.typography.bodyMedium,
                                    color = if (detail.body.isBlank()) colors.foregroundMuted else colors.foreground,
                                    modifier = Modifier.padding(14.dp),
                                )
                            }
                            if (detail.bodyTruncated) {
                                Text(
                                    text = IssuesStrings.bodyTruncatedNotice(locale),
                                    style = MaterialTheme.typography.labelSmall,
                                    color = colors.foregroundMuted,
                                )
                            }
                        }
                    }
                    if (state.hasOlderComments) {
                        item(key = "older-comments") {
                            OutlinedButton(
                                onClick = onLoadOlderComments,
                                enabled = !state.isLoadingComments,
                                modifier = Modifier.fillMaxWidth(),
                            ) {
                                Text(IssuesStrings.loadOlderComments(locale))
                            }
                        }
                    }
                    if (state.comments.isEmpty()) {
                        item(key = "no-comments") {
                            Text(
                                text = IssuesStrings.noComments(locale),
                                style = MaterialTheme.typography.bodySmall,
                                color = colors.foregroundMuted,
                            )
                        }
                    } else {
                        items(state.comments, key = { it.id }) { comment ->
                            Surface(
                                shape = RoundedCornerShape(12.dp),
                                color = colors.card,
                                border = BorderStroke(0.5.dp, colors.border),
                                modifier = Modifier.fillMaxWidth(),
                            ) {
                                Column(modifier = Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                                    Text(
                                        text = "@${comment.author?.login ?: "unknown"}",
                                        style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.SemiBold),
                                        color = colors.foreground,
                                    )
                                    Text(
                                        text = comment.body,
                                        style = MaterialTheme.typography.bodyMedium,
                                        color = colors.foreground,
                                    )
                                }
                            }
                        }
                    }
                }
                GoatHairline()
                Row(
                    modifier = Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    OutlinedTextField(
                        value = commentDraft,
                        onValueChange = { commentDraft = it },
                        placeholder = { Text(IssuesStrings.commentPlaceholder(locale)) },
                        modifier = Modifier.weight(1f),
                        maxLines = 4,
                    )
                    Button(
                        onClick = { onPostComment(commentDraft) { commentDraft = "" } },
                        enabled = commentDraft.isNotBlank() && !state.isSubmittingWrite && state.capabilities?.comment != false,
                    ) {
                        Text(IssuesStrings.postComment(locale))
                    }
                }
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun IssueCreateModalSheet(
    locale: Locale,
    isSubmitting: Boolean,
    onDismiss: () -> Unit,
    onSubmit: (title: String, body: String) -> Unit,
) {
    val colors = GoatTheme.colors
    var title by remember { mutableStateOf("") }
    var body by remember { mutableStateOf("") }
    ModalBottomSheet(onDismissRequest = onDismiss, containerColor = colors.card) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp, vertical = 8.dp)
                .navigationBarsPadding(),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Text(
                text = IssuesStrings.newIssue(locale),
                style = MaterialTheme.typography.titleMedium.copy(fontWeight = FontWeight.SemiBold),
                color = colors.foreground,
            )
            OutlinedTextField(
                value = title,
                onValueChange = { title = it },
                label = { Text(IssuesStrings.titleLabel(locale)) },
                singleLine = true,
                modifier = Modifier.fillMaxWidth(),
            )
            OutlinedTextField(
                value = body,
                onValueChange = { body = it },
                label = { Text(IssuesStrings.descriptionLabel(locale)) },
                minLines = 3,
                maxLines = 8,
                modifier = Modifier.fillMaxWidth(),
            )
            Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End) {
                TextButton(onClick = onDismiss) { Text(IssuesStrings.cancel(locale)) }
                Button(
                    onClick = { onSubmit(title, body) },
                    enabled = title.isNotBlank() && !isSubmitting,
                ) {
                    Text(IssuesStrings.createIssueAction(locale))
                }
            }
            Spacer(Modifier.height(8.dp))
        }
    }
}

@Composable
private fun IssueStateBadge(state: IssueState, locale: Locale) {
    val colors = GoatTheme.colors
    val fg = if (state == IssueState.OPEN) colors.prOpen else colors.prClosed
    val bg = if (state == IssueState.OPEN) colors.prOpenSurface else colors.prClosedSurface
    Surface(
        shape = RoundedCornerShape(999.dp),
        color = bg,
        border = BorderStroke(0.5.dp, fg.copy(alpha = 0.35f)),
    ) {
        Text(
            text = if (state == IssueState.OPEN) IssuesStrings.stateOpen(locale) else IssuesStrings.stateClosed(locale),
            style = MaterialTheme.typography.labelSmall.copy(fontWeight = FontWeight.SemiBold),
            color = fg,
            modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp),
        )
    }
}

@Composable
private fun IssueLabelPill(label: IssueLabel) {
    val colors = GoatTheme.colors
    val dotColor = remember(label.color) {
        val hex = label.color.removePrefix("#")
        runCatching { Color(android.graphics.Color.parseColor("#$hex")) }.getOrDefault(colors.foregroundMuted)
    }
    Surface(
        shape = RoundedCornerShape(999.dp),
        color = colors.groupedCard,
        border = BorderStroke(0.5.dp, colors.border),
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(5.dp),
        ) {
            Box(modifier = Modifier.size(6.dp).clip(CircleShape).background(dotColor))
            Text(text = label.name, style = MaterialTheme.typography.labelSmall, color = colors.foreground)
        }
    }
}
