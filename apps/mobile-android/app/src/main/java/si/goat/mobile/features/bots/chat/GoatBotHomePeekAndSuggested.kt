package si.goat.mobile.features.bots.chat

import androidx.compose.material.icons.outlined.PushPin
import si.goat.mobile.designsystem.components.GoatSwitchRow
import si.goat.mobile.designsystem.l10n.describedAs
import si.goat.mobile.features.bots.tab.BotPinSwitch
import si.goat.mobile.features.bots.tab.LocalBotPinSwitch
import si.goat.mobile.features.bots.tab.pinsFullText
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.outlined.AutoStories
import androidx.compose.material.icons.outlined.Code
import androidx.compose.material.icons.outlined.Computer
import androidx.compose.material.icons.outlined.Edit
import androidx.compose.material.icons.outlined.ErrorOutline
import androidx.compose.material.icons.outlined.Repeat
import androidx.compose.material.icons.outlined.Tune
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.l10n.threadCopy
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.bots.pool.BotPoolPrimaryCard

/** Home tab body: Suggested actions, Work card, and Routines card (`MobileBotWork.tsx:519-710`). */
@Composable
internal fun GoatBotHomeTabBody(
    state: GoatBotFullUiState,
    botName: String,
    viewModel: GoatBotFullViewModel,
    onCloseToChat: () -> Unit,
    onNewRoutine: (() -> Unit)?,
    onCustomize: (() -> Unit)?,
    onRoutineEdit: (() -> Unit)? = null,
    onPairComputer: (() -> Unit)?,
    onManageComputers: (() -> Unit)? = null,
    onOpenChannels: (() -> Unit)? = null,
    onOpenLibrary: () -> Unit = { viewModel.selectHomeTab(GoatBotHomeTab.LIBRARY) },
    canOpenThread: (environmentId: String, threadId: String) -> Boolean,
    onOpenThread: ((environmentId: String, threadId: String) -> Unit)?,
) {
    val colors = GoatTheme.colors
    val suggestions = GoatBotHomeSuggestions.resolve(
        snapshot = state.snapshot,
        botName = botName,
        canPairDestination = onPairComputer != null,
        canDraftRoutine = onNewRoutine != null,
        canCustomizeDestination = onCustomize != null,
    )
    Column(verticalArrangement = Arrangement.spacedBy(16.dp)) {
        LocalBotPinSwitch.current?.let { BotPinSwitchCard(it) }
        GoatBotHomeStatusCard(
            snapshot = state.snapshot,
            onManageComputers = onManageComputers,
            onHomeMoved = viewModel::load,
            onChooseModel = {
                onCloseToChat()
                viewModel.openModelPicker()
            },
            onOpenTask = { task ->
                val thread = task.ownThread?.takeIf { onOpenThread != null && canOpenThread(it.environmentId, it.threadId) }
                if (thread != null) onOpenThread?.invoke(thread.environmentId, thread.threadId) else viewModel.openTaskPeek(task.taskId)
            },
            onOpenChat = onCloseToChat,
        )
        BotPoolPrimaryCard(state.snapshot)
        GoatBotHomeSuggestedSection(
            suggestions = suggestions.map { it.localized(botName, state.snapshot?.isMember == true) },
            onAct = { id ->
                when (id) {
                    GoatBotSuggestionId.PAIR_COMPUTER -> onPairComputer?.invoke()
                    GoatBotSuggestionId.NEW_ROUTINE -> onNewRoutine?.invoke()
                    GoatBotSuggestionId.CUSTOMIZE -> onCustomize?.invoke()
                }
            },
            onHide = viewModel::hideSuggestion,
        )
        GoatBotHomeWorkSection(
            state = state,
            botName = botName,
            viewModel = viewModel,
            onCloseToChat = onCloseToChat,
            canOpenThread = canOpenThread,
            onOpenThread = onOpenThread,
        )
        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Row(
                modifier = Modifier.fillMaxWidth().heightIn(min = 36.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = stringResource(R.string.bot_home_routines_heading),
                    style = MaterialTheme.typography.titleMedium,
                    color = colors.foreground,
                    modifier = Modifier.weight(1f).semantics { heading() },
                )
                if (onNewRoutine != null) {
                    TextButton(
                        onClick = onNewRoutine,
                        modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                    ) {
                        Text(
                            text = stringResource(R.string.bot_home_new_routine),
                            style = MaterialTheme.typography.labelLarge,
                            color = colors.foreground,
                        )
                    }
                }
            }
            GoatBotRoutinesBodyContent(
                state = state,
                viewModel = viewModel,
                embedded = true,
                onRoutineEdit = onRoutineEdit,
            )
        }
        GoatBotHomeSettingsAndComputers(
            snapshot = state.snapshot,
            botName = botName,
            onOpenSettings = onCustomize,
            onOpenLibrary = onOpenLibrary,
            onPairComputer = onPairComputer,
            onManageComputers = onManageComputers,
            onOpenChannels = onOpenChannels,
        )
    }
}

@Composable
internal fun BotPinSwitchCard(pin: BotPinSwitch) {
    val colors = GoatTheme.colors
    Surface(
        modifier = Modifier.fillMaxWidth(),
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.groupedCard,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
    ) {
        GoatSwitchRow(
            title = stringResource(R.string.bot_pin_to_top),
            checked = pin.isPinned,
            onCheckedChange = pin.onChange,
            subtitle = pin.fullAt?.let { pinsFullText(it) } ?: stringResource(R.string.bot_pin_to_top_detail),
            leading = { Icon(Icons.Outlined.PushPin, null, Modifier.size(20.dp), tint = colors.foregroundMuted) },
            enabled = pin.canChange,
        )
    }
}

/**
 * Suggested actions section mirroring RN `MobileBotSuggested.tsx:29-109` & `MobileBotWork.tsx:519-539`.
 * Shows at most two next steps whose destinations are real, each with a Hide button.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun GoatBotHomeSuggestedSection(
    suggestions: List<GoatBotSuggestion>,
    onAct: (GoatBotSuggestionId) -> Unit,
    onHide: (GoatBotSuggestionId) -> Unit,
) {
    if (suggestions.isEmpty()) return
    val colors = GoatTheme.colors
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(
            text = stringResource(R.string.bot_home_suggested_heading),
            style = MaterialTheme.typography.titleMedium,
            color = colors.foreground,
            modifier = Modifier.semantics { heading() },
        )
        suggestions.forEach { suggestion ->
            val hideLabel = stringResource(R.string.b22_bot_suggest_hide, suggestion.title)
            Surface(
                modifier = Modifier.fillMaxWidth(),
                shape = RoundedCornerShape(GoatTokens.CardRadius),
                color = colors.groupedCard,
                border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                tonalElevation = 0.dp,
                shadowElevation = 0.dp,
            ) {
                Column(
                    modifier = Modifier.padding(start = 16.dp, end = 16.dp, top = 12.dp, bottom = 8.dp),
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Icon(
                            imageVector = suggestionIcon(suggestion.id),
                            contentDescription = null,
                            tint = colors.foreground,
                            modifier = Modifier.size(16.dp),
                        )
                        Text(
                            text = suggestion.title,
                            style = MaterialTheme.typography.bodyMedium,
                            fontWeight = FontWeight.Medium,
                            color = colors.foreground,
                            modifier = Modifier.weight(1f),
                        )
                    }
                    Text(
                        text = suggestion.body,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                    )
                    FlowRow(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalArrangement = Arrangement.Center,
                    ) {
                        Box(
                            modifier = Modifier
                                .heightIn(min = GoatTokens.MinTouchTarget)
                                .clickable(role = Role.Button) { onAct(suggestion.id) },
                            contentAlignment = Alignment.CenterStart,
                        ) {
                            Surface(
                                shape = RoundedCornerShape(50),
                                color = colors.card,
                                border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                                tonalElevation = 0.dp,
                                shadowElevation = 0.dp,
                            ) {
                                Text(
                                    text = suggestion.action,
                                    style = MaterialTheme.typography.labelLarge,
                                    color = colors.foreground,
                                    modifier = Modifier.padding(horizontal = 14.dp, vertical = 8.dp),
                                )
                            }
                        }
                        Box(
                            modifier = Modifier
                                .heightIn(min = GoatTokens.MinTouchTarget)
                                .widthIn(min = GoatTokens.MinTouchTarget)
                                .clickable(role = Role.Button) { onHide(suggestion.id) }
                                .semantics { contentDescription = hideLabel },
                            contentAlignment = Alignment.CenterEnd,
                        ) {
                            Text(
                                text = stringResource(R.string.bot_home_hide),
                                style = MaterialTheme.typography.bodySmall,
                                color = colors.foregroundMuted,
                                modifier = Modifier.padding(horizontal = 4.dp),
                            )
                        }
                    }
                }
            }
        }
    }
}

private fun suggestionIcon(id: GoatBotSuggestionId): ImageVector = when (id) {
    GoatBotSuggestionId.PAIR_COMPUTER -> Icons.Outlined.Computer
    GoatBotSuggestionId.NEW_ROUTINE -> Icons.Outlined.Repeat
    GoatBotSuggestionId.CUSTOMIZE -> Icons.Outlined.Tune
}

/** Task Peek overlay inside GOAT Bot Home sheet mirroring RN `MobileBotPeek.tsx:40-265`. */
@Composable
internal fun GoatBotTaskPeekOverlay(
    task: GoatBotWorkTask,
    peek: GoatBotTaskPeek?,
    loading: Boolean,
    failed: Boolean = false,
    canOpenThread: (environmentId: String, threadId: String) -> Boolean,
    onOpenThread: ((environmentId: String, threadId: String) -> Unit)?,
    onBack: () -> Unit,
) {
    val colors = GoatTheme.colors
    val threads = peek?.threads?.takeIf { it.isNotEmpty() } ?: task.threads
    val activity = peek?.activity ?: task.activityPreview
    val firstThread = threads.firstOrNull()
    val canOpenPrimary = firstThread != null &&
        onOpenThread != null &&
        canOpenThread(firstThread.environmentId, firstThread.threadId)

    Column(
        modifier = Modifier
            .fillMaxWidth()
            .padding(top = 8.dp, bottom = 24.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Box(
            modifier = Modifier
                .heightIn(min = GoatTokens.MinTouchTarget)
                .clickable(role = Role.Button, onClick = onBack)
                .describedAs(stringResource(R.string.label_back_home, task.title)),
            contentAlignment = Alignment.CenterStart,
        ) {
            Surface(
                shape = RoundedCornerShape(50),
                color = colors.groupedCard,
                border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                tonalElevation = 0.dp,
                shadowElevation = 0.dp,
            ) {
                Row(
                    modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Text(text = "‹", style = MaterialTheme.typography.titleMedium, color = colors.foreground)
                    Text(
                        text = task.title,
                        style = MaterialTheme.typography.bodyMedium,
                        fontWeight = FontWeight.SemiBold,
                        color = colors.foreground,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        }
        Text(
            text = GoatBotHomeWorkLogic.peekMetadataLine(task.localized(), task.localizedWords()),
            style = MaterialTheme.typography.bodySmall,
            color = colors.foregroundMuted,
        )

        if (failed && activity.isEmpty()) {
            val isKo = java.util.Locale.getDefault().language.equals("ko", ignoreCase = true)
            Text(text = if (isKo) "이 스레드의 메시지를 불러올 수 없습니다." else "Couldn't load this thread's messages.", style = MaterialTheme.typography.bodySmall, color = colors.danger)
        } else if (loading && activity.isEmpty()) {
            val isKo = java.util.Locale.getDefault().language.equals("ko", ignoreCase = true)
            Text(text = if (isKo) "메시지 불러오는 중…" else "Loading messages…", style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
        } else if (activity.isEmpty()) {
            val isKo = java.util.Locale.getDefault().language.equals("ko", ignoreCase = true)
            Text(text = if (isKo) "아직 메시지가 없습니다." else "No messages yet.", style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
        } else {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                activity.forEach { item ->
                    when (item) {
                        is GoatBotPeekActivityItem.WorkFold -> GoatBotPeekWorkFoldRow(item)
                        is GoatBotPeekActivityItem.Message -> Surface(
                            shape = RoundedCornerShape(16.dp),
                            color = colors.groupedCard,
                            tonalElevation = 0.dp,
                            shadowElevation = 0.dp,
                        ) {
                            Text(
                                text = item.text,
                                style = MaterialTheme.typography.bodyMedium,
                                color = colors.foreground,
                                modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp),
                            )
                        }
                    }
                }
            }
            val copy = threadCopy()
            val activityLines = activity.mapNotNull { item ->
                when (item) {
                    is GoatBotPeekActivityItem.WorkFold -> item.headingLabel(copy)
                    is GoatBotPeekActivityItem.Message -> item.text.takeIf { it.isNotBlank() }
                }
            }
            if (activityLines.isNotEmpty()) {
                GoatBotTaskActivityDisclosure(entries = activityLines)
            }
        }

        if (threads.isNotEmpty()) {
            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Text(
                    text = stringResource(R.string.tab_threads),
                    style = MaterialTheme.typography.labelMedium,
                    color = colors.foregroundMuted,
                    modifier = Modifier.semantics { heading() },
                )
                threads.forEach { thread ->
                    val title = thread.title?.takeIf { it.isNotBlank() } ?: "Work thread"
                    val openable = onOpenThread != null && canOpenThread(thread.environmentId, thread.threadId)
                    if (openable) {
                        Box(
                            modifier = Modifier
                                .fillMaxWidth()
                                .heightIn(min = GoatTokens.MinTouchTarget)
                                .clickable(role = Role.Button) {
                                    onOpenThread?.invoke(thread.environmentId, thread.threadId)
                                }
                                .describedAs(stringResource(R.string.b22_attachment_open_a11y, title)),
                            contentAlignment = Alignment.CenterStart,
                        ) {
                            Text(
                                text = title,
                                style = MaterialTheme.typography.bodyMedium,
                                color = colors.foreground,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                    } else {
                        Text(
                            text = title,
                            style = MaterialTheme.typography.bodyMedium,
                            color = colors.foregroundMuted,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                }
            }
        }

        if (canOpenPrimary) {
            val primaryThread = firstThread!!
            Spacer(modifier = Modifier.size(4.dp))
            Button(
                onClick = { onOpenThread?.invoke(primaryThread.environmentId, primaryThread.threadId) },
                colors = ButtonDefaults.buttonColors(
                    containerColor = colors.primary,
                    contentColor = colors.onPrimary,
                ),
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = GoatTokens.MinTouchTarget),
            ) {
                Text(text = stringResource(R.string.bot_home_go_to_thread), style = MaterialTheme.typography.labelLarge)
            }
        }
    }
}

@Composable
private fun GoatBotPeekWorkFoldRow(fold: GoatBotPeekActivityItem.WorkFold) {
    val colors = GoatTheme.colors
    var expanded by remember(fold.key) { mutableStateOf(false) }
    Column(modifier = Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(4.dp)) {
        if (fold.completedSteps.isNotEmpty()) {
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .clickable(role = Role.Button) { expanded = !expanded },
                contentAlignment = Alignment.CenterStart,
            ) {
                Surface(
                    shape = RoundedCornerShape(50),
                    color = colors.groupedCard,
                    border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                    tonalElevation = 0.dp,
                    shadowElevation = 0.dp,
                ) {
                    Row(
                        modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(4.dp),
                    ) {
                        Icon(
                            imageVector = if (expanded) Icons.Rounded.KeyboardArrowDown else Icons.AutoMirrored.Rounded.KeyboardArrowRight,
                            contentDescription = null,
                            tint = colors.foregroundMuted,
                            modifier = Modifier.size(16.dp),
                        )
                        Text(
                            text = fold.headingLabel(threadCopy()),
                            style = MaterialTheme.typography.labelMedium,
                            color = colors.foregroundMuted,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                }
            }
            if (expanded) {
                Column(
                    modifier = Modifier.fillMaxWidth().padding(start = 12.dp),
                    verticalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    fold.completedSteps.forEach { step -> GoatBotPeekStepItem(step, live = false) }
                }
            }
        } else {
            Text(
                text = fold.headingLabel(threadCopy()),
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
                modifier = Modifier.fillMaxWidth(),
            )
        }
        fold.liveStep?.let { live -> GoatBotPeekStepItem(live, live = true) }
    }
}

@Composable
private fun GoatBotPeekStepItem(step: GoatBotPeekStep, live: Boolean) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier.fillMaxWidth(),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        if (live) {
            Box(
                modifier = Modifier
                    .size(8.dp)
                    .clip(CircleShape)
                    .background(colors.attention),
            )
        } else {
            Icon(
                imageVector = when (step.kind) {
                    GoatBotPeekStepKind.READ -> Icons.Outlined.AutoStories
                    GoatBotPeekStepKind.EDIT -> Icons.Outlined.Edit
                    GoatBotPeekStepKind.FAILED -> Icons.Outlined.ErrorOutline
                    GoatBotPeekStepKind.RUN -> Icons.Outlined.Code
                },
                contentDescription = null,
                tint = if (step.kind == GoatBotPeekStepKind.FAILED) colors.danger else colors.foregroundMuted,
                modifier = Modifier.size(14.dp),
            )
        }
        Text(
            text = step.label,
            style = MaterialTheme.typography.bodySmall,
            color = if (step.kind == GoatBotPeekStepKind.FAILED) colors.danger else colors.foregroundMuted,
            maxLines = 2,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
    }
}
