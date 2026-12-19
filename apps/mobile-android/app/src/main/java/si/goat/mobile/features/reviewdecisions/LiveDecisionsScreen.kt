package si.goat.mobile.features.reviewdecisions

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.core.LiveDecisionItem
import si.goat.mobile.core.LiveDecisionKind
import si.goat.mobile.core.LiveOverflowThreadRef
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

/**
 * Live `Decisions` route screen.
 *
 * RN truth:
 * - apps/mobile/src/features/decisions/DecisionsRouteScreen.tsx:44-394
 * - apps/mobile/src/features/decisions/DecisionDurableCard.tsx:11-54
 * - apps/mobile/src/features/decisions/RemoteInboxThreadRow.tsx:11-55
 * - apps/mobile/src/features/threads/PendingApprovalCard.tsx:48-72
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun LiveDecisionsScreen(
    viewModel: LiveDecisionsViewModel,
    onBack: () -> Unit,
    onOpenDecisionHistory: (() -> Unit)?,
    onOpenThread: ((environmentId: String, threadId: String) -> Unit)?,
    modifier: Modifier = Modifier,
) {
    // Live inbox updates flow from LiveDecisionsViewModel's subscription (useDecisionInbox.ts:118-121).
    val state by viewModel.uiState.collectAsState()
    val colors = GoatTheme.colors
    val current = state.current

    Column(modifier = modifier.fillMaxSize().background(colors.screen)) {
        Row(
            modifier = Modifier.fillMaxWidth().padding(horizontal = 8.dp, vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            IconButton(onClick = onBack, modifier = Modifier.sizeIn(minWidth = 48.dp, minHeight = 48.dp)) {
                Icon(Icons.AutoMirrored.Outlined.ArrowBack, contentDescription = "Back", tint = colors.foreground)
            }
            Text(
                text = LiveDecisionsFormat.SCREEN_TITLE,
                style = MaterialTheme.typography.titleLarge,
                color = colors.foreground,
                modifier = Modifier.weight(1f).padding(start = 4.dp),
            )
        }
        Column(
            modifier = Modifier
                .fillMaxSize()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 16.dp)
                .padding(top = 12.dp, bottom = 32.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            Text(LiveDecisionsFormat.INTRO, fontSize = 14.sp, color = colors.foregroundMuted)
            if (onOpenDecisionHistory != null) {
                DecisionActionButton(
                    label = LiveDecisionsFormat.HISTORY_BUTTON_LABEL,
                    primary = false,
                    onClick = onOpenDecisionHistory,
                )
            }
            if (state.loading) {
                Text(
                    text = if (current != null) "Checking more decisions…" else "Loading decisions…",
                    fontSize = 14.sp,
                    color = colors.foregroundMuted,
                    modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                )
            }
            if (state.paused) {
                Text(
                    text = "Checking this decision before you answer.",
                    fontSize = 14.sp,
                    color = colors.foregroundMuted,
                )
            }
            state.overflowThreads.forEach { overflow ->
                OverflowThreadCard(overflow, onOpenThread)
            }
            state.outdatedErrors.forEach { err ->
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .background(colors.card, RoundedCornerShape(GoatTokens.CardRadius))
                        .border(1.dp, colors.border, RoundedCornerShape(GoatTokens.CardRadius))
                        .padding(14.dp),
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Text(
                        text = err.threadId,
                        fontWeight = FontWeight.Medium,
                        color = colors.foreground,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    Text(
                        text = "Update GOAT 2 on ${err.environmentLabel}",
                        fontSize = 14.sp,
                        color = colors.foreground,
                        modifier = Modifier.semantics { liveRegion = LiveRegionMode.Assertive },
                    )
                }
            }
            if (state.hasNonOutdatedErrors) {
                Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    Text(
                        text = "Some decisions could not be loaded.",
                        fontSize = 14.sp,
                        color = colors.danger,
                        modifier = Modifier.semantics { liveRegion = LiveRegionMode.Assertive },
                    )
                    state.loadError?.takeIf { it != "Some decisions could not be loaded." }?.let { message ->
                        Text(message, fontSize = 14.sp, color = colors.foregroundMuted)
                    }
                    state.actionableErrors.forEach { err ->
                        Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                            Text(err.message, fontSize = 14.sp, color = colors.foregroundMuted)
                            if (onOpenThread != null) {
                                DecisionActionButton(
                                    label = "Go to thread",
                                    primary = false,
                                    onClick = { onOpenThread(err.environmentId, err.threadId) },
                                )
                            }
                        }
                    }
                    DecisionActionButton(label = "Retry", primary = false, onClick = viewModel::refresh)
                }
            }
            if (state.unlistedApprovals > 0) {
                Text(
                    text = LiveDecisionsFormat.unlistedApprovalsNotice(state.unlistedApprovals),
                    fontSize = 14.sp,
                    color = colors.foregroundMuted,
                )
            }
            if (current == null && !state.partial) {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .background(colors.card, RoundedCornerShape(GoatTokens.CardRadius))
                        .border(1.dp, colors.border, RoundedCornerShape(GoatTokens.CardRadius))
                        .padding(20.dp),
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Text(
                        text = "No pending thread requests",
                        style = MaterialTheme.typography.titleMedium,
                        color = colors.foreground,
                    )
                    Text(
                        text = "Pending questions and approvals from connected environments will appear here.",
                        fontSize = 14.sp,
                        color = colors.foregroundMuted,
                    )
                }
            }
            if (current != null) {
                ActiveDecisionSection(
                    state = state,
                    item = current,
                    onSelectDecisionOption = { optionId -> viewModel.selectDecisionOption(current.id, optionId) },
                    onSubmitDecision = viewModel::submitCurrentDecision,
                    onRespondApproval = viewModel::respondCurrentApproval,
                    onSelectUserInputOption = { qId, value -> viewModel.selectUserInputOption(current.id, qId, value) },
                    onUpdateUserInputCustomAnswer = { qId, text ->
                        viewModel.updateUserInputCustomAnswer(current.id, qId, text)
                    },
                    onSubmitUserInput = viewModel::submitCurrentUserInput,
                    onSkip = viewModel::skip,
                    onOpenThread = onOpenThread,
                )
            }
        }
    }
}

@Composable
private fun OverflowThreadCard(
    overflow: LiveOverflowThreadRef,
    onOpenThread: ((environmentId: String, threadId: String) -> Unit)?,
) {
    val colors = GoatTheme.colors
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .background(colors.card, RoundedCornerShape(GoatTokens.CardRadius))
            .border(1.dp, colors.border, RoundedCornerShape(GoatTokens.CardRadius))
            .padding(14.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Text(
            text = overflow.threadTitle.ifBlank { overflow.threadId },
            fontWeight = FontWeight.Medium,
            color = colors.foreground,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        val subtitle = listOfNotNull(overflow.projectTitle, overflow.environmentLabel).joinToString(" \u00b7 ")
        Text(subtitle, fontSize = 14.sp, color = colors.foregroundMuted, maxLines = 1, overflow = TextOverflow.Ellipsis)
        if (onOpenThread != null) {
            DecisionActionButton(
                label = "Open thread",
                primary = false,
                onClick = { onOpenThread(overflow.environmentId, overflow.threadId) },
            )
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ActiveDecisionSection(
    state: LiveDecisionsUiState,
    item: LiveDecisionItem,
    onSelectDecisionOption: (String) -> Unit,
    onSubmitDecision: () -> Unit,
    onRespondApproval: (String) -> Unit,
    onSelectUserInputOption: (String, String) -> Unit,
    onUpdateUserInputCustomAnswer: (String, String) -> Unit,
    onSubmitUserInput: () -> Unit,
    onSkip: () -> Unit,
    onOpenThread: ((environmentId: String, threadId: String) -> Unit)?,
) {
    val colors = GoatTheme.colors
    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Text(
            text = LiveDecisionsFormat.queueCountLabel(state.queue.size, state.partial),
            fontSize = 14.sp,
            color = colors.foregroundMuted,
        )
        Text(
            text = item.threadTitle.ifBlank { item.threadId },
            fontWeight = FontWeight.Bold,
            fontSize = 14.sp,
            color = colors.foreground,
        )
        item.parentTitle?.takeIf { it.isNotBlank() }?.let { parent ->
            Text("Asked by an agent in $parent", fontSize = 12.sp, color = colors.foregroundMuted)
        }
        Text(
            text = LiveDecisionsFormat.environmentStatusLine(item.environmentLabel, state.position, state.queue.size),
            fontSize = 12.sp,
            color = colors.foregroundMuted,
        )
        if (item.routedToParent) {
            val routedNotice = item.parentTitle?.takeIf { it.isNotBlank() }
                ?.let { "$it is handling this first. You can still answer." }
                ?: "Its parent agent is handling this first. You can still answer."
            Text(routedNotice, fontSize = 14.sp, color = colors.foregroundMuted)
        }
        if (!item.escalationBy.isNullOrBlank() && !item.escalationReason.isNullOrBlank()) {
            Text(
                text = "Handed to you by ${item.escalationBy}: ${item.escalationReason}",
                fontSize = 14.sp,
                color = colors.foregroundMuted,
            )
        }
        when (item.kind) {
            LiveDecisionKind.DECISION -> DurableDecisionCard(
                item = item,
                selectedOptionId = state.selectedDecisionOption(item),
                disabled = !item.canOperate || state.paused,
                responding = state.responding,
                onSelectOption = onSelectDecisionOption,
                onSubmit = onSubmitDecision,
            )
            LiveDecisionKind.APPROVAL -> ApprovalDecisionCard(
                item = item,
                disabled = !item.canOperate || state.paused || state.responding,
                onRespond = onRespondApproval,
            )
            LiveDecisionKind.USER_INPUT -> UserInputDecisionCard(
                item = item,
                drafts = state.userInputDrafts(item),
                canSubmit = state.resolvedUserInputAnswers(item) != null && !item.isNotResumable,
                disabled = !item.canOperate || state.paused,
                responding = state.responding,
                onSelectOption = onSelectUserInputOption,
                onUpdateCustomAnswer = onUpdateUserInputCustomAnswer,
                onSubmit = onSubmitUserInput,
            )
            LiveDecisionKind.HANDOFF, LiveDecisionKind.SECRET -> ThreadOnlyRequestCard(item)
        }
        state.currentError?.let { errorMessage ->
            Text(
                text = errorMessage,
                fontSize = 14.sp,
                color = colors.danger,
                modifier = Modifier.semantics { liveRegion = LiveRegionMode.Assertive },
            )
        }
        FlowRow(
            horizontalArrangement = Arrangement.spacedBy(12.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            DecisionActionButton(
                label = "Skip",
                primary = false,
                enabled = !state.responding,
                onClick = onSkip,
            )
            if (onOpenThread != null) {
                DecisionActionButton(
                    label = "Go to thread",
                    primary = false,
                    onClick = { onOpenThread(item.environmentId, item.threadId) },
                )
            }
        }
        Text(
            text = "To answer with attachments, open the thread.",
            fontSize = 12.sp,
            color = colors.foregroundMuted,
        )
    }
}

/** RN `DecisionDurableCard` (apps/mobile/src/features/decisions/DecisionDurableCard.tsx:11-54). */
@Composable
private fun DurableDecisionCard(
    item: LiveDecisionItem,
    selectedOptionId: String?,
    disabled: Boolean,
    responding: Boolean,
    onSelectOption: (String) -> Unit,
    onSubmit: () -> Unit,
) {
    val colors = GoatTheme.colors
    val record = item.record
    val options = record?.options.orEmpty()
    val chosen = options.firstOrNull { it.id == selectedOptionId }
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .background(colors.card, RoundedCornerShape(GoatTokens.CardRadius))
            .border(1.dp, colors.border, RoundedCornerShape(GoatTokens.CardRadius))
            .padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Text(record?.title ?: item.title, style = MaterialTheme.typography.titleMedium, color = colors.foreground)
        val context = record?.context ?: item.body
        if (!context.isNullOrBlank()) {
            Text(context, fontSize = 14.sp, color = colors.foregroundMuted)
        }
        options.forEach { option ->
            val label = if (record?.recommended == option.id) "${option.label} (recommended)" else option.label
            val isSelected = selectedOptionId == option.id
            DecisionActionButton(
                label = label,
                primary = isSelected,
                enabled = !disabled,
                fullWidth = true,
                selectedState = isSelected,
                onClick = { onSelectOption(option.id) },
            )
        }
        chosen?.consequence?.takeIf { it.isNotBlank() }?.let { consequence ->
            Text(consequence, fontSize = 12.sp, color = colors.foregroundMuted)
        }
        DecisionActionButton(
            label = if (responding) "Waiting for the decision to update…" else "Submit decision",
            primary = true,
            enabled = !disabled && !responding && chosen != null,
            fullWidth = true,
            onClick = onSubmit,
        )
    }
}

@Composable
private fun ApprovalDecisionCard(
    item: LiveDecisionItem,
    disabled: Boolean,
    onRespond: (String) -> Unit,
) {
    val colors = GoatTheme.colors
    val options = item.approvalOptions.ifEmpty { LiveDecisionsFormat.defaultApprovalOptions }
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .background(colors.card, RoundedCornerShape(GoatTokens.CardRadius))
            .border(1.dp, colors.border, RoundedCornerShape(GoatTokens.CardRadius))
            .padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Text(item.title, style = MaterialTheme.typography.titleMedium, color = colors.foreground)
        if (!item.body.isNullOrBlank()) {
            Text(item.body, fontSize = 14.sp, color = colors.foregroundMuted)
        }
        options.forEachIndexed { index, option ->
            DecisionActionButton(
                label = option.label,
                primary = index == 0,
                enabled = !disabled,
                fullWidth = true,
                onClick = { onRespond(option.decision) },
            )
        }
    }
}

/** RN `DecisionQuestionCard` (apps/mobile/src/features/decisions/DecisionsRouteScreen.tsx:334-394). */
@Composable
private fun UserInputDecisionCard(
    item: LiveDecisionItem,
    drafts: Map<String, UserInputQuestionDraft>,
    canSubmit: Boolean,
    disabled: Boolean,
    responding: Boolean,
    onSelectOption: (String, String) -> Unit,
    onUpdateCustomAnswer: (String, String) -> Unit,
    onSubmit: () -> Unit,
) {
    val colors = GoatTheme.colors
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .background(colors.card, RoundedCornerShape(GoatTokens.CardRadius))
            .border(1.dp, colors.border, RoundedCornerShape(GoatTokens.CardRadius))
            .padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Text("Fill in the pending answers", style = MaterialTheme.typography.titleMedium, color = colors.foreground)
        item.userInputQuestions.forEach { question ->
            val draft = drafts[question.id] ?: UserInputQuestionDraft()
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(question.question, fontSize = 15.sp, color = colors.foreground)
                question.options.forEach { option ->
                    val isSelected = draft.selectedOption == option.value
                    val label = if (option.description.isNullOrBlank()) option.label else "${option.label}: ${option.description}"
                    DecisionActionButton(
                        label = label,
                        primary = isSelected,
                        enabled = !disabled,
                        fullWidth = true,
                        selectedState = isSelected,
                        onClick = { onSelectOption(question.id, option.value) },
                    )
                }
                OutlinedTextField(
                    value = draft.customAnswer,
                    onValueChange = { onUpdateCustomAnswer(question.id, it) },
                    enabled = !disabled,
                    modifier = Modifier.fillMaxWidth().semantics { contentDescription = question.question },
                    placeholder = { Text("Or type a custom answer", color = colors.foregroundMuted) },
                    colors = OutlinedTextFieldDefaults.colors(
                        focusedBorderColor = colors.focus,
                        unfocusedBorderColor = colors.border,
                        focusedTextColor = colors.foreground,
                        unfocusedTextColor = colors.foreground,
                    ),
                )
            }
        }
        DecisionActionButton(
            label = if (responding) "Waiting for thread update…" else "Submit answers",
            primary = canSubmit,
            enabled = !disabled && !responding && canSubmit,
            fullWidth = true,
            onClick = onSubmit,
        )
        if (disabled) {
            Text("This connection cannot submit answers.", fontSize = 12.sp, color = colors.foregroundMuted)
        }
    }
}

@Composable
private fun ThreadOnlyRequestCard(item: LiveDecisionItem) {
    val colors = GoatTheme.colors
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .background(colors.card, RoundedCornerShape(GoatTokens.CardRadius))
            .border(1.dp, colors.border, RoundedCornerShape(GoatTokens.CardRadius))
            .padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Text(item.title, style = MaterialTheme.typography.titleMedium, color = colors.foreground)
        if (!item.body.isNullOrBlank()) {
            Text(item.body, fontSize = 14.sp, color = colors.foregroundMuted)
        }
    }
}

@Composable
private fun DecisionActionButton(
    label: String,
    primary: Boolean,
    enabled: Boolean = true,
    fullWidth: Boolean = false,
    selectedState: Boolean? = null,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    Button(
        onClick = onClick,
        enabled = enabled,
        modifier = Modifier
            .then(if (fullWidth) Modifier.fillMaxWidth() else Modifier)
            .heightIn(min = 48.dp)
            .semantics {
                contentDescription = label
                if (selectedState != null) selected = selectedState
            },
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        colors = ButtonDefaults.buttonColors(
            containerColor = if (primary) colors.primary else colors.secondarySurface,
            contentColor = if (primary) colors.onPrimary else colors.foreground,
            disabledContainerColor = colors.secondarySurface,
            disabledContentColor = colors.foregroundMuted,
        ),
    ) {
        Text(label, fontSize = 14.sp)
    }
}
