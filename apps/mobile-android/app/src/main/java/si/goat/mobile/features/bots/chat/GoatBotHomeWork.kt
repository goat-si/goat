package si.goat.mobile.features.bots.chat

import androidx.compose.ui.res.stringResource
import si.goat.mobile.R

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.outlined.CheckCircle
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.Code
import androidx.compose.material.icons.outlined.ErrorOutline
import androidx.compose.material.icons.outlined.PushPin
import androidx.compose.material.icons.outlined.Search
import androidx.compose.material.icons.outlined.WorkOutline
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/**
 * Work section mirroring RN `MobileBotWork.tsx:540-670`: followed threads, task search,
 * waiting-in-chat notice, offline/error messages, and grouped tasks with Show more/Show less.
 */
@Composable
internal fun GoatBotHomeWorkSection(
    state: GoatBotFullUiState,
    botName: String,
    viewModel: GoatBotFullViewModel,
    onCloseToChat: () -> Unit,
    canOpenThread: (environmentId: String, threadId: String) -> Boolean,
    onOpenThread: ((environmentId: String, threadId: String) -> Unit)?,
) {
    val colors = GoatTheme.colors
    val snapshot = state.snapshot
    val workEnabled = GoatBotHomeWorkLogic.isWorkListEnabled(snapshot)
    val followed = GoatBotHomeWorkLogic.visibleFollowedThreads(snapshot)
    val showSearch = GoatBotHomeWorkLogic.showTaskSearch(snapshot)
    val unavailable = GoatBotHomeWorkLogic.workUnavailableMessage(snapshot, botName)
    val tasks = snapshot?.workTasks.orEmpty()
    val showList = workEnabled || (snapshot != null && snapshot.refusedBy == null && tasks.isNotEmpty())
    val partition = GoatBotHomeWorkLogic.partitionTasks(tasks, showAllFinished = true)
    val expanded = state.showAllFinishedTasks
    var revealLimit by rememberSaveable(snapshot?.botId) { mutableStateOf(GoatBotWorkFold.REVEAL_STEP) }
    val visible = GoatBotWorkFold.visible(partition, revealLimit.takeIf { expanded })

    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(
            text = stringResource(R.string.bot_home_work_heading),
            style = MaterialTheme.typography.titleMedium,
            color = colors.foreground,
            modifier = Modifier.semantics { heading() },
        )
        Surface(
            modifier = Modifier.fillMaxWidth(),
            shape = RoundedCornerShape(GoatTokens.CardRadius),
            color = colors.groupedCard,
            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
            tonalElevation = 0.dp,
            shadowElevation = 0.dp,
        ) {
            Column(
                modifier = Modifier.padding(horizontal = 16.dp, vertical = 12.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                if (followed.isNotEmpty()) {
                    GoatBotFollowedThreadsBlock(
                        threads = followed,
                        stoppingKeys = state.stoppingFollowedThreadKeys,
                        canOpenThread = canOpenThread,
                        onOpenThread = onOpenThread,
                        onStopFollowing = viewModel::stopFollowingThread,
                    )
                    HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
                }

                if (showSearch) {
                    GoatBotTaskSearchBlock(
                        botName = botName,
                        search = state.taskSearch,
                        onQueryChange = viewModel::updateTaskSearchQuery,
                        onRetry = viewModel::retryTaskSearch,
                        onSelectHit = { hit ->
                            val own = hit.ownThread
                            if (own != null && onOpenThread != null && canOpenThread(own.environmentId, own.threadId)) {
                                onOpenThread(own.environmentId, own.threadId)
                            } else {
                                viewModel.openTaskPeek(hit.taskId, fromSearch = hit)
                            }
                        },
                    )
                }

                if ((snapshot?.turnsWaitingInChatCount ?: 0) > 0) {
                    Box(
                        modifier = Modifier
                            .fillMaxWidth()
                            .heightIn(min = GoatTokens.MinTouchTarget)
                            .clickable(role = Role.Button, onClick = onCloseToChat),
                        contentAlignment = Alignment.CenterStart,
                    ) {
                        Text(
                            text = stringResource(R.string.bot_home_waiting_in_chat, botName),
                            style = MaterialTheme.typography.bodyMedium,
                            color = colors.foreground,
                        )
                    }
                }

                if (snapshot?.workErrorMessage != null) {
                    if (snapshot.workAccessDenied) {
                        Text(
                            text = stringResource(R.string.bot_home_work_access_denied, botName),
                            style = MaterialTheme.typography.bodyMedium,
                            color = colors.foregroundMuted,
                        )
                    } else {
                        Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                            Text(
                                text = stringResource(R.string.bot_home_work_load_failed, botName),
                                style = MaterialTheme.typography.bodyMedium,
                                color = colors.danger,
                            )
                            TextButton(
                                onClick = viewModel::load,
                                modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                            ) {
                                Text(stringResource(R.string.bot_roster_retry), style = MaterialTheme.typography.labelLarge, color = colors.foreground)
                            }
                        }
                    }
                }

                if (unavailable != null) {
                    Text(
                        text = unavailable,
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foregroundMuted,
                    )
                }

                if (showList) {
                    if (partition.isEmpty) {
                        if (snapshot?.workErrorMessage == null) {
                            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                                Text(
                                    text = stringResource(R.string.bot_home_no_recent_tasks),
                                    style = MaterialTheme.typography.bodyMedium,
                                    fontWeight = FontWeight.Medium,
                                    color = colors.foreground,
                                )
                                Text(
                                    text = stringResource(R.string.bot_home_no_recent_tasks_detail, botName),
                                    style = MaterialTheme.typography.bodySmall,
                                    color = colors.foregroundMuted,
                                )
                            }
                        }
                    } else {
                        visible.tasks.forEachIndexed { index, task ->
                            if (index > 0) {
                                HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
                            }
                            val workExpanded = task.taskId in state.expandedWorkTaskIds
                            GoatBotWorkTaskRow(
                                listed = task,
                                openable = workEnabled,
                                workExpanded = workExpanded,
                                onToggleWork = { viewModel.toggleWorkTaskExpanded(task.taskId) },
                                onClick = { viewModel.openTaskPeek(task.taskId) },
                            )
                            if (workExpanded) {
                                GoatBotTaskChildWorkDetails(
                                    task = task,
                                    openable = workEnabled,
                                    canOpenThread = canOpenThread,
                                    onOpenThread = onOpenThread,
                                )
                            }
                        }
                        if (visible.hiddenCount > 0 || expanded) {
                            HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
                            GoatBotWorkFoldFooter(
                                hiddenCount = visible.hiddenCount,
                                expanded = expanded,
                                onShowMore = {
                                    if (expanded) revealLimit += GoatBotWorkFold.REVEAL_STEP else viewModel.toggleShowAllFinishedTasks()
                                },
                                onShowLess = {
                                    revealLimit = GoatBotWorkFold.REVEAL_STEP
                                    viewModel.toggleShowAllFinishedTasks()
                                },
                            )
                        }
                        if (partition.snoozed.isNotEmpty()) {
                            GoatBotSnoozedTasksSection(
                                snoozed = partition.snoozed,
                                expanded = state.showSnoozedTasks,
                                openable = workEnabled,
                                onToggle = viewModel::toggleShowSnoozedTasks,
                                onOpenTask = { id -> viewModel.openTaskPeek(id) },
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun GoatBotFollowedThreadsBlock(
    threads: List<GoatBotFollowedThread>,
    stoppingKeys: Set<String>,
    canOpenThread: (String, String) -> Boolean,
    onOpenThread: ((String, String) -> Unit)?,
    onStopFollowing: (String, String) -> Unit,
) {
    val colors = GoatTheme.colors
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(
            text = stringResource(R.string.bot_home_followed_threads),
            style = MaterialTheme.typography.labelMedium,
            color = colors.foregroundMuted,
            modifier = Modifier.semantics { heading() },
        )
        threads.forEachIndexed { index, row ->
            if (index > 0) HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
            val key = "${row.environmentId}:${row.threadId}"
            val stopping = key in stoppingKeys
            val label = row.title?.takeIf { it.isNotBlank() } ?: stringResource(R.string.bot_home_open_followed_thread)
            val openable = onOpenThread != null && canOpenThread(row.environmentId, row.threadId)
            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                if (openable) {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .heightIn(min = GoatTokens.MinTouchTarget)
                            .clickable(role = Role.Button) { onOpenThread?.invoke(row.environmentId, row.threadId) }
                            .semantics { contentDescription = label },
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(
                            text = label,
                            style = MaterialTheme.typography.bodyMedium,
                            fontWeight = FontWeight.Medium,
                            color = colors.foreground,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f),
                        )
                        Icon(
                            imageVector = Icons.AutoMirrored.Rounded.KeyboardArrowRight,
                            contentDescription = null,
                            tint = colors.foregroundMuted,
                            modifier = Modifier.size(18.dp),
                        )
                    }
                } else {
                    Text(
                        text = label,
                        style = MaterialTheme.typography.bodyMedium,
                        fontWeight = FontWeight.Medium,
                        color = colors.foreground,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                row.status?.takeIf { it.isNotBlank() }?.let { status ->
                    Text(text = status, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                }
                row.pullRequest?.takeIf { it.isNotBlank() }?.let { pr ->
                    Text(text = pr, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                }
                if (row.canStopFollowing) {
                    TextButton(
                        onClick = { onStopFollowing(row.environmentId, row.threadId) },
                        enabled = !stopping,
                        modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                    ) {
                        Text(
                            text = if (stopping) stringResource(R.string.w11f_remote_stopping_ellipsis) else stringResource(R.string.bot_home_stop_following),
                            style = MaterialTheme.typography.labelLarge,
                            color = colors.foreground,
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun GoatBotTaskSearchBlock(
    botName: String,
    search: GoatBotTaskSearchUiState,
    onQueryChange: (String) -> Unit,
    onRetry: () -> Unit,
    onSelectHit: (GoatBotTaskSearchHit) -> Unit,
) {
    val colors = GoatTheme.colors
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = GoatTokens.MinTouchTarget)
                .clip(RoundedCornerShape(10.dp))
                .background(colors.card)
                .border(GoatTokens.BorderWidth, colors.border, RoundedCornerShape(10.dp))
                .padding(start = 12.dp, end = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Icon(
                imageVector = Icons.Outlined.Search,
                contentDescription = null,
                tint = colors.foregroundMuted,
                modifier = Modifier.size(18.dp),
            )
            Box(modifier = Modifier.weight(1f), contentAlignment = Alignment.CenterStart) {
                if (search.query.isEmpty()) {
                    Text(
                        text = stringResource(R.string.bot_home_search_tasks),
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foregroundMuted,
                    )
                }
                val searchA11y = stringResource(R.string.bot_home_search_tasks_a11y, botName)
                val keyboard = LocalSoftwareKeyboardController.current
                BasicTextField(
                    value = search.query,
                    onValueChange = onQueryChange,
                    singleLine = true,
                    textStyle = MaterialTheme.typography.bodyMedium.copy(color = colors.foreground),
                    cursorBrush = SolidColor(colors.foreground),
                    keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
                    keyboardActions = KeyboardActions(onSearch = { keyboard?.hide() }),
                    modifier = Modifier
                        .fillMaxWidth()
                        .semantics { contentDescription = searchA11y },
                )
            }
            if (search.query.isNotEmpty()) {
                IconButton(
                    onClick = { onQueryChange("") },
                    modifier = Modifier.size(GoatTokens.MinTouchTarget),
                ) {
                    Icon(
                        imageVector = Icons.Outlined.Close,
                        contentDescription = stringResource(R.string.fleet_clear),
                        tint = colors.foregroundMuted,
                        modifier = Modifier.size(18.dp),
                    )
                }
            }
        }
        val statusLine = GoatBotHomeWorkLogic.searchStatusLine(search)
        if (search.loading) {
            Text(text = stringResource(R.string.palette_searching), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
        } else if (search.failed) {
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .clickable(role = Role.Button, onClick = onRetry),
                contentAlignment = Alignment.CenterStart,
            ) {
                Text(
                    text = stringResource(R.string.bot_home_search_tasks_failed),
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.danger,
                )
            }
        } else {
            search.result?.tasks.orEmpty().forEach { hit ->
                val hitLabel = hit.startedLabel?.let { "${hit.title}, $it" } ?: hit.title
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = GoatTokens.MinTouchTarget)
                        .clickable(role = Role.Button) { onSelectHit(hit) }
                        .semantics { contentDescription = hitLabel }
                        .padding(vertical = 4.dp),
                    verticalArrangement = Arrangement.Center,
                ) {
                    Text(
                        text = hit.title,
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foreground,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    hit.startedLabel?.let { started ->
                        Text(
                            text = started,
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.foregroundMuted,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                }
            }
            if (statusLine != null) {
                Text(text = statusLine, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
            }
        }
    }
}

@Composable
private fun GoatBotWorkTaskRow(
    listed: GoatBotWorkTask,
    openable: Boolean,
    workExpanded: Boolean = false,
    onToggleWork: (() -> Unit)? = null,
    onClick: () -> Unit,
) {
    val task = listed.localized()
    val colors = GoatTheme.colors
    val label = GoatBotHomeWorkLogic.taskAccessibilityLabel(task, task.localizedWords())
    Column(modifier = Modifier.fillMaxWidth()) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = GoatTokens.MinTouchTarget)
                .alpha(if (openable) 1f else 0.6f)
                .clickable(enabled = openable, role = Role.Button, onClick = onClick)
                .semantics { contentDescription = label }
                .padding(vertical = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
        when (task.section) {
            GoatBotWorkSection.RUNNING -> Box(
                modifier = Modifier
                    .size(8.dp)
                    .clip(CircleShape)
                    .background(colors.attention),
            )
            GoatBotWorkSection.WAITING -> Icon(
                imageVector = Icons.Outlined.ErrorOutline,
                contentDescription = null,
                tint = colors.warning,
                modifier = Modifier.size(16.dp),
            )
            GoatBotWorkSection.FINISHED -> Icon(
                imageVector = Icons.Outlined.CheckCircle,
                contentDescription = null,
                tint = colors.foregroundMuted,
                modifier = Modifier.size(16.dp),
            )
        }
        Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Text(
                    text = task.title,
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                task.remoteHosts.firstOrNull()?.takeIf { it.isNotBlank() }?.let { host ->
                    Surface(
                        shape = RoundedCornerShape(50),
                        color = colors.card,
                        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                        tonalElevation = 0.dp,
                        shadowElevation = 0.dp,
                    ) {
                        Text(
                            text = host,
                            style = MaterialTheme.typography.labelMedium,
                            color = colors.foregroundMuted,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.padding(horizontal = 8.dp, vertical = 2.dp),
                        )
                    }
                }
            }
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                if (task.pinned) {
                    Icon(
                        imageVector = Icons.Outlined.PushPin,
                        contentDescription = null,
                        tint = colors.foregroundMuted,
                        modifier = Modifier.size(13.dp),
                    )
                }
                if (task.unread) {
                    Box(
                        modifier = Modifier
                            .size(7.dp)
                            .clip(CircleShape)
                            .background(colors.attention),
                    )
                }
                val unreadWord = stringResource(R.string.bot_home_task_unread)
                val meta = buildList {
                    add(task.statusLabel)
                    if (task.lastActivityLabel.isNotBlank()) add(task.lastActivityLabel)
                    if (task.unread) add(unreadWord)
                }.joinToString(" · ")
                Text(
                    text = meta,
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f, fill = false),
                )
                task.workKind?.let { kind ->
                    Icon(
                        imageVector = if (kind == GoatBotWorkKind.CODING) Icons.Outlined.Code else Icons.Outlined.WorkOutline,
                        contentDescription = null,
                        tint = colors.foregroundMuted,
                        modifier = Modifier.size(13.dp),
                    )
                    Text(
                        text = kind.localizedLabel(),
                        style = MaterialTheme.typography.labelMedium,
                        color = colors.foregroundMuted,
                        maxLines = 1,
                    )
                }
            }
        }
        if (onToggleWork != null && (task.threads.isNotEmpty() || task.activityPreview.isNotEmpty())) {
            TextButton(
                onClick = onToggleWork,
                modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
            ) {
                Text(
                    text = stringResource(if (workExpanded) R.string.b22_bot_hide_work else R.string.b22_bot_show_work),
                    style = MaterialTheme.typography.labelMedium,
                    color = colors.foregroundMuted,
                )
            }
        }
    }
        if (!task.summary.isNullOrBlank()) {
            GoatBotTaskSummaryFold(
                workKey = task.taskId,
                summary = task.summary,
                modifier = Modifier.padding(start = 26.dp, bottom = 4.dp),
            )
        }
    }
}
