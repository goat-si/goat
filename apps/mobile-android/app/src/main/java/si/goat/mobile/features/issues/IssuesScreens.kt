package si.goat.mobile.features.issues

import androidx.compose.ui.platform.LocalContext
import si.goat.mobile.designsystem.components.UnsentText
import si.goat.mobile.features.richcontent.RichContentWebLinks
import androidx.activity.compose.BackHandler
import si.goat.mobile.designsystem.l10n.appCopy
import si.goat.mobile.features.prs.activity.PullRequestMarkdownText
import si.goat.mobile.R
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.material.icons.automirrored.rounded.OpenInNew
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
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.ErrorOutline
import androidx.compose.material.icons.rounded.Inbox
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material3.Button
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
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
import androidx.compose.runtime.saveable.Saver
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import java.util.Locale
import si.goat.mobile.core.models.NewTaskProject
import si.goat.mobile.designsystem.components.GoatDiscardDialog
import si.goat.mobile.designsystem.components.GoatFeedbackBanner
import si.goat.mobile.designsystem.components.GoatHairline
import si.goat.mobile.designsystem.components.GoatLoadingSkeleton
import si.goat.mobile.designsystem.components.GoatMenu
import si.goat.mobile.designsystem.components.GoatMenuAction
import si.goat.mobile.designsystem.components.GoatStateCard
import si.goat.mobile.designsystem.components.rememberDiscardGuard
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.prs.ui.PullRequestCardHeader
import si.goat.mobile.features.prs.ui.PullRequestEmptyState

/**
 * Forge Issues list; detail and create are their own routes (IssueDestinations.kt).
 * Neutral surfaces, 0.5dp hairlines, monochrome controls, semantic color only in status/label badges.
 */
@Composable
internal fun IssuesScreen(
    viewModel: IssuesViewModel,
    projects: List<NewTaskProject>,
    project: NewTaskProject,
    onSelectProject: (NewTaskProject) -> Unit,
    onNavigateBack: () -> Unit,
    onShowPullRequests: () -> Unit,
    onOpenIssue: (IssueRef) -> Unit,
    /** Gets a listed issue, whose repository the new one belongs to, when there is one. */
    onCreateIssue: (IssueListItem?) -> Unit,
    modifier: Modifier = Modifier,
) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val locale = currentIssuesLocale()
    val createIssue = { onCreateIssue(state.items.firstOrNull()) }

    LaunchedEffect(viewModel) {
        if (state.items.isEmpty() && !state.isLoading && state.errorMessage == null) {
            viewModel.loadIssues()
        }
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
            IconButton(onClick = createIssue) {
                Icon(Icons.Rounded.Add, contentDescription = IssuesStrings.newIssue(locale), tint = colors.foreground)
            }
        }
        GoatHairline()
        ForgeListSwitch(showsIssues = true, onSwitch = onShowPullRequests)
        if (projects.size > 1) {
            IssueProjectPicker(projects = projects, selected = project, locale = locale, onSelect = onSelectProject)
        }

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
                        detail = appCopy().phrase(state.errorMessage.orEmpty()),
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
                        onPrimaryClick = createIssue,
                    )
                }
            }
            else -> {
                LazyColumn(
                    modifier = Modifier.fillMaxSize(),
                    contentPadding = PaddingValues(16.dp),
                    verticalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    items(state.items, key = { "issue:${it.repository}#${it.number}" }) { item ->
                        IssueRowCard(item = item, locale = locale, onClick = { onOpenIssue(item.ref) })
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
}

@Composable
private fun IssueProjectPicker(
    projects: List<NewTaskProject>,
    selected: NewTaskProject,
    locale: Locale,
    onSelect: (NewTaskProject) -> Unit,
) {
    var open by remember { mutableStateOf(false) }
    Box(modifier = Modifier.padding(horizontal = 8.dp)) {
        TextButton(onClick = { open = true }) {
            Text(
                text = selected.title,
                color = GoatTheme.colors.foreground,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f, fill = false),
            )
            Icon(
                Icons.Rounded.KeyboardArrowDown,
                contentDescription = IssuesStrings.chooseProject(locale),
                tint = GoatTheme.colors.foregroundMuted,
                modifier = Modifier.size(18.dp),
            )
        }
        GoatMenu(
            expanded = open,
            onDismissRequest = { open = false },
            items = projects.map { candidate ->
                GoatMenuAction(
                    id = "${candidate.environmentId}:${candidate.id}",
                    title = candidate.title,
                    onClick = { onSelect(candidate) },
                    subtitle = candidate.workspaceRoot,
                    selected = candidate.ref == selected.ref,
                )
            },
        )
    }
}

/** Shown while no connected machine has a Git project. */
@Composable
internal fun IssuesUnavailableScreen(onNavigateBack: () -> Unit, onShowPullRequests: (() -> Unit)? = null) {
    val locale = currentIssuesLocale()
    Column(modifier = Modifier.fillMaxSize().background(GoatTheme.colors.screen).navigationBarsPadding()) {
        PullRequestCardHeader(title = IssuesStrings.title(locale), onBack = onNavigateBack, titleAlignedStart = true)
        if (onShowPullRequests != null) ForgeListSwitch(showsIssues = true, onSwitch = onShowPullRequests)
        PullRequestEmptyState(title = IssuesStrings.noRepositories(locale), detail = IssuesStrings.noRepositoriesDetail(locale))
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
internal fun IssueDetailScreen(
    viewModel: IssuesViewModel,
    commentKey: String,
    onRetry: () -> Unit,
    onNavigateBack: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val locale = currentIssuesLocale()
    val colors = GoatTheme.colors
    // Saves what is unsent, which is nothing while the comment is on its way.
    var commentDraft by rememberSaveable(
        saver = Saver(save = { UnsentText[commentKey] }, restore = { mutableStateOf(UnsentText.restore(commentKey, it)) }),
    ) { mutableStateOf(UnsentText[commentKey]) }
    val detail = state.selectedDetail

    state.editor?.let { IssueEditSheet(it, state.isSubmittingWrite, locale, viewModel) }
    Column(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen)
            .statusBarsPadding()
            .navigationBarsPadding()
            .imePadding(),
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
                if (state.capabilities?.update == true) {
                    TextButton(onClick = viewModel::openEditor, enabled = !state.isSubmittingWrite) {
                        Text(IssuesStrings.edit(locale), color = colors.foreground)
                    }
                }
                IssueStateButton(detail.state, canToggle && !state.isSubmittingWrite, locale, viewModel::changeIssueState)
            }
        }
        GoatHairline()

        state.bannerMessage?.let { msg ->
            GoatFeedbackBanner(
                message = msg,
                isDanger = true,
                onDismiss = viewModel::dismissBanner,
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
                        detail = appCopy().phrase(state.detailErrorMessage.orEmpty()),
                        primaryLabel = IssuesStrings.retry(locale),
                        onPrimaryClick = onRetry,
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
                                if (detail.body.isBlank()) {
                                    Text(
                                        text = IssuesStrings.noDescription(locale),
                                        style = MaterialTheme.typography.bodyMedium,
                                        color = colors.foregroundMuted,
                                        modifier = Modifier.padding(14.dp),
                                    )
                                } else {
                                    PullRequestMarkdownText(detail.body, Modifier.padding(14.dp), changeRequestUrl = detail.url)
                                }
                            }
                            IssueMetadata(detail)
                            if (detail.bodyTruncated) {
                                Text(
                                    text = IssuesStrings.bodyTruncatedNotice(locale),
                                    style = MaterialTheme.typography.labelSmall,
                                    color = colors.foregroundMuted,
                                )
                            }
                            if (detail.url.startsWith("https://") || detail.url.startsWith("http://")) {
                                val browser = LocalUriHandler.current
                                val context = LocalContext.current
                                OutlinedButton(onClick = { RichContentWebLinks.openBrowserOrSay(context, browser, detail.url) }) {
                                    Icon(Icons.AutoMirrored.Rounded.OpenInNew, contentDescription = null, modifier = Modifier.size(16.dp))
                                    Text(stringResource(R.string.b25_open_in_browser), color = colors.foreground, modifier = Modifier.padding(start = 6.dp))
                                }
                            }
                        }
                    }
                    if (state.hasOlderComments) {
                        item(key = "older-comments") {
                            OutlinedButton(
                                onClick = viewModel::loadOlderComments,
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
                        items(state.comments, key = { "comment:${it.id}" }) { comment ->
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
                                    PullRequestMarkdownText(comment.body, changeRequestUrl = detail.url)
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
                        onValueChange = {
                            commentDraft = it
                            UnsentText[commentKey] = it
                        },
                        enabled = !state.isSubmittingWrite,
                        placeholder = { Text(IssuesStrings.commentPlaceholder(locale)) },
                        modifier = Modifier.weight(1f),
                        maxLines = 4,
                    )
                    Button(
                        onClick = {
                            val sent = commentDraft
                            UnsentText[commentKey] = ""
                            viewModel.postComment(sent, onFailure = { UnsentText.giveBack(commentKey, sent) }) { commentDraft = "" }
                        },
                        enabled = commentDraft.isNotBlank() && !state.isSubmittingWrite && state.capabilities?.comment != false,
                    ) {
                        Text(IssuesStrings.postComment(locale))
                    }
                }
            }
        }
    }
}

/** The new issue form (WEB forge/NewIssueDialog.tsx), as its own route. */
@Composable
internal fun IssueCreateScreen(
    viewModel: IssuesViewModel,
    projectTitle: String,
    onNavigateBack: () -> Unit,
    onCreated: (IssueWriteResult.Created, repository: Pair<String, String>) -> Unit,
) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val locale = currentIssuesLocale()
    var title by rememberSaveable { mutableStateOf("") }
    var body by rememberSaveable { mutableStateOf("") }
    LaunchedEffect(viewModel) { viewModel.prepareNewIssue() }
    val hasText = title.isNotBlank() || body.isNotBlank()
    val discard = rememberDiscardGuard(isDirty = hasText, onClose = onNavigateBack)
    BackHandler(enabled = hasText, onBack = discard::close)
    GoatDiscardDialog(discard)
    Column(modifier = Modifier.fillMaxSize().background(GoatTheme.colors.screen).navigationBarsPadding().imePadding()) {
        PullRequestCardHeader(
            title = IssuesStrings.newIssue(locale),
            subtitle = projectTitle,
            onBack = discard::close,
            titleAlignedStart = true,
        )
        Column(
            modifier = Modifier.weight(1f).verticalScroll(rememberScrollState()).padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            state.bannerMessage?.let { message ->
                GoatFeedbackBanner(message = message, isDanger = true, onDismiss = viewModel::dismissBanner)
            }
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
                minLines = 6,
                modifier = Modifier.fillMaxWidth(),
            )
            state.newIssue?.let { metadata ->
                IssuePeopleAndLabels(
                    metadata = metadata,
                    enabled = !state.isSubmittingWrite,
                    locale = locale,
                    onSearch = viewModel::searchNewIssueCandidates,
                    onToggleLabel = { name -> viewModel.updateNewIssue { copy(labels = labels.toggled(name)) } },
                    onToggleAssignee = { name -> viewModel.updateNewIssue { copy(assignees = assignees.toggled(name)) } },
                )
            }
            Button(
                onClick = { viewModel.createIssue(title, body, onCreated) },
                enabled = title.isNotBlank() && !state.isSubmittingWrite,
                modifier = Modifier.fillMaxWidth(),
            ) {
                Text(IssuesStrings.createIssueAction(locale))
            }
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

/** The labels and assignees, which the edit sheet can change. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun IssueMetadata(detail: IssueDetail) {
    if (detail.labels.isNotEmpty()) {
        FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            detail.labels.forEach { IssueLabelPill(it) }
        }
    }
    if (detail.assignees.isNotEmpty()) {
        Text(
            text = detail.assignees.joinToString(" ") { "@${it.login}" },
            style = MaterialTheme.typography.labelSmall,
            color = GoatTheme.colors.foregroundMuted,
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
