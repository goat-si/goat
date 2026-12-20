package si.goat.mobile.ui.features.inbox

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.HelpOutline
import androidx.compose.material.icons.outlined.GppMaybe
import androidx.compose.material.icons.outlined.Lock
import androidx.compose.material.icons.outlined.NotificationsActive
import androidx.compose.material.icons.outlined.Snooze
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.KeyboardArrowUp
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.R
import si.goat.mobile.core.InboxBucket
import si.goat.mobile.core.InboxItem
import si.goat.mobile.core.InboxItemKind
import si.goat.mobile.ui.components.GoatFilterPill
import si.goat.mobile.ui.components.GoatPillButton
import si.goat.mobile.ui.components.GoatPrimaryButton
import si.goat.mobile.ui.components.GoatSemanticBadge
import si.goat.mobile.ui.theme.GoatColorTokens
import si.goat.mobile.ui.theme.GoatLayout
import si.goat.mobile.ui.theme.GoatRadius
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens
import si.goat.mobile.ui.theme.GoatType
import si.goat.mobile.ui.theme.hairline
import si.goat.mobile.ui.theme.iconMuted
import si.goat.mobile.ui.workspace.HomeMachineFilterMenu
import si.goat.mobile.ui.workspace.HomeMachinePill

internal data class InboxKindBadgeSpec(
    val label: String,
    val containerColor: Color,
    val contentColor: Color,
)

/**
 * Pure badge mapping obeying `PHIL-02` (Default Is Silent) & `PHIL-03` (Tactile Monochrome):
 * - Finished (`RUN_DONE`) rows omit any completion badge (unread emphasis uses SemiBold 600 title).
 * - Running (`RUN_ACTIVE`) rows stay monochrome ink/surface (zero green status tint).
 * - Actionable live signals (`APPROVAL`, `DECISION`, `QUESTION`) use `attention`; `FAILURE` uses `danger`.
 */
internal fun inboxKindBadgeSpec(
    kind: InboxItemKind,
    colors: GoatColorTokens,
    isResolved: Boolean = false,
): InboxKindBadgeSpec? = when (kind) {
    InboxItemKind.APPROVAL -> if (isResolved) {
        InboxKindBadgeSpec("Approval", colors.groupedCard, colors.foregroundMuted)
    } else {
        InboxKindBadgeSpec("Approval", colors.attentionSurface, colors.attention)
    }
    InboxItemKind.DECISION -> if (isResolved) {
        InboxKindBadgeSpec("Decision", colors.groupedCard, colors.foregroundMuted)
    } else {
        InboxKindBadgeSpec("Decision", colors.attentionSurface, colors.attention)
    }
    InboxItemKind.QUESTION -> if (isResolved) {
        InboxKindBadgeSpec("Question", colors.groupedCard, colors.foregroundMuted)
    } else {
        InboxKindBadgeSpec("Question", colors.attentionSurface, colors.attention)
    }
    InboxItemKind.FAILURE -> if (isResolved) {
        InboxKindBadgeSpec("Failed", colors.groupedCard, colors.foregroundMuted)
    } else {
        InboxKindBadgeSpec("Failed", colors.dangerSurface, colors.danger)
    }
    InboxItemKind.RUN_ACTIVE -> InboxKindBadgeSpec("Running", colors.groupedCard, colors.foregroundMuted)
    InboxItemKind.RUN_DONE -> null
    InboxItemKind.MENTION -> InboxKindBadgeSpec("Update", colors.groupedCard, colors.foregroundMuted)
}

/**
 * Count label (`"2 need you"`) + `Grouped | Focus` segmented pill toggle matching
 * `Home--inbox-two-waiting.png` and `Home--inbox-focus-mode.png`.
 */
@Composable
internal fun InboxModeHeaderRow(
    needsYouCount: Int,
    viewMode: InboxViewMode,
    showModeToggle: Boolean,
    onSelectViewMode: (InboxViewMode) -> Unit,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 4.dp),
        horizontalArrangement = Arrangement.SpaceBetween,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            text = if (needsYouCount > 0) "$needsYouCount need you" else "All caught up",
            style = GoatType.Caption.copy(
                fontWeight = FontWeight.Medium,
                fontSize = 14.sp,
                fontFeatureSettings = GoatTokens.TabularFontFeature,
            ),
            color = colors.foregroundMuted,
        )

        if (showModeToggle) {
            Row(
                modifier = Modifier
                    .clip(CircleShape)
                    .background(colors.card, CircleShape)
                    .border(GoatLayout.BorderWidth, colors.border, CircleShape)
                    .padding(horizontal = 3.dp)
                    .selectableGroup(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(2.dp),
            ) {
                InboxViewMode.entries.forEach { mode ->
                    val active = viewMode == mode
                    Box(
                        modifier = Modifier
                            .sizeIn(minWidth = 68.dp, minHeight = GoatLayout.MinTouchTarget)
                            .selectable(
                                selected = active,
                                role = Role.Tab,
                                onClick = { onSelectViewMode(mode) },
                            )
                            .padding(vertical = 4.dp),
                        contentAlignment = Alignment.Center,
                    ) {
                        Box(
                            modifier = Modifier
                                .heightIn(min = 38.dp)
                                .clip(CircleShape)
                                .then(
                                    if (active) {
                                        Modifier.background(colors.groupedCard, CircleShape)
                                    } else {
                                        Modifier
                                    },
                                )
                                .padding(horizontal = 14.dp, vertical = 8.dp),
                            contentAlignment = Alignment.Center,
                        ) {
                            Text(
                                text = mode.label,
                                style = GoatType.Pill.copy(
                                    fontWeight = if (active) FontWeight.SemiBold else FontWeight.Medium,
                                ),
                                color = if (active) colors.foreground else colors.foregroundMuted,
                                maxLines = 1,
                            )
                        }
                    }
                }
            }
        }
    }
}

/**
 * Machine filter pill + kind filter chips (`All N`, `Approvals N`, `Questions N`, `Decisions N`,
 * `Snoozed N`) matching `Home--inbox-two-waiting.png` and `Home--inbox-focus-mode.png`.
 */
@Composable
internal fun InboxFilterChipRow(
    state: InboxUiState,
    onSelectMachine: (String?) -> Unit,
    onSelectKindFilter: (InboxKindFilter) -> Unit,
    onOpenPairing: () -> Unit,
) {
    var machineMenuOpen by remember { mutableStateOf(false) }
    val onlineCount = state.hosts.count { it.isOnline }
    val totalCount = state.hosts.size

    Row(
        modifier = Modifier
            .fillMaxWidth()
            .horizontalScroll(rememberScrollState()),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box {
            HomeMachinePill(
                selectedMachineName = state.selectedMachine,
                onlineCount = onlineCount,
                totalCount = totalCount,
                needsYouCount = state.needsYouCount,
                active = state.selectedMachine != null,
                onClick = {
                    if (state.hosts.isEmpty()) {
                        onOpenPairing()
                    } else {
                        machineMenuOpen = true
                    }
                },
            )
            HomeMachineFilterMenu(
                expanded = machineMenuOpen,
                hosts = state.hosts,
                selectedMachineName = state.selectedMachine,
                onDismiss = { machineMenuOpen = false },
                onSelectMachine = onSelectMachine,
                onPairMachine = onOpenPairing,
            )
        }

        InboxKindFilter.entries
            .filter { filter -> filter == InboxKindFilter.ALL || state.countForKindFilter(filter) > 0 }
            .forEach { filter ->
                GoatFilterPill(
                    label = filter.label,
                    selected = state.kindFilter == filter,
                    onClick = { onSelectKindFilter(filter) },
                    count = state.countForKindFilter(filter),
                )
            }
    }
}

/**
 * Grouped waiting card per machine with single-open inline accordion matching
 * `Home--inbox-two-waiting.png` and RN `InboxTabScreen.tsx:1049-1350`.
 */
@Composable
internal fun InboxGroupedMachineCard(
    group: InboxMachineGroup,
    threadTitlesById: Map<String, String>,
    expandedItemId: String?,
    inFlightItemIds: Set<String>,
    draftAnswers: Map<String, String>,
    selectedOptions: Map<String, String>,
    onToggleExpand: (String) -> Unit,
    onOpenThread: (String) -> Unit,
    onRespondApproval: (InboxItem, Boolean) -> Unit,
    onSelectOption: (String, String) -> Unit,
    onDraftAnswerChange: (String, String) -> Unit,
    onSubmitAnswer: (String, String?) -> Unit,
    onSnooze: (String) -> Unit,
    onUnsnooze: (String) -> Unit,
) {
    val colors = GoatTheme.colors
    val cardShape = RoundedCornerShape(GoatRadius.InboxCard)

    Column(
        modifier = Modifier
            .fillMaxWidth()
            .clip(cardShape)
            .background(colors.card, cardShape)
            .border(GoatLayout.BorderWidth, colors.border, cardShape),
    ) {
        // Machine header row (card surface + amber count)
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .background(colors.card)
                .padding(horizontal = 16.dp, vertical = 12.dp),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text = group.environmentName,
                style = GoatType.SectionTitle.copy(fontSize = 14.sp),
                color = colors.foreground,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier
                    .weight(1f)
                    .semantics { heading() },
            )
            Text(
                text = group.items.size.toString(),
                style = GoatTokens.TabularNumericStyle.copy(fontSize = 14.sp, fontWeight = FontWeight.Medium),
                color = colors.attention,
            )
        }

        HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.hairline)

        group.items.forEachIndexed { index, item ->
            val isExpanded = expandedItemId == item.id
            val isInFlight = item.id in inFlightItemIds
            val kindLabel = inboxItemKindDisplayLabel(item.kind)
            val threadTitle = threadTitlesById[item.threadId].orEmpty().ifBlank { item.environmentName }

            if (index > 0) {
                HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.hairline)
            }

            // Collapsed/header row on recessed groupedCard surface
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .background(colors.groupedCard)
                    .heightIn(min = 60.dp)
                    .semantics {
                        stateDescription = if (isExpanded) "Expanded" else "Collapsed"
                    }
                    .clickable(role = Role.Button, onClick = { onToggleExpand(item.id) })
                    .padding(horizontal = 16.dp, vertical = 12.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Box(
                    modifier = Modifier
                        .size(8.dp)
                        .clip(CircleShape)
                        .background(colors.attention),
                )
                Column(
                    modifier = Modifier.weight(1f),
                    verticalArrangement = Arrangement.spacedBy(2.dp),
                ) {
                    Text(
                        text = item.title,
                        style = GoatType.RowTitle.copy(fontWeight = FontWeight.SemiBold, fontSize = 15.sp),
                        color = colors.foreground,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    Text(
                        text = "$kindLabel · $threadTitle",
                        style = GoatType.Caption,
                        color = colors.foregroundMuted,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                Icon(
                    imageVector = if (isExpanded) Icons.Rounded.KeyboardArrowUp else Icons.Rounded.KeyboardArrowDown,
                    contentDescription = null,
                    tint = colors.iconMuted,
                    modifier = Modifier.size(18.dp),
                )
            }

            if (isExpanded) {
                HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.hairline)
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .background(colors.card)
                        .padding(16.dp),
                    verticalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    if (item.summary.isNotBlank()) {
                        Text(
                            text = item.summary,
                            style = GoatType.Body,
                            color = colors.foregroundMuted,
                        )
                    }
                    val commandPreview = item.commandPreview
                    if (!commandPreview.isNullOrBlank()) {
                        Surface(
                            shape = RoundedCornerShape(12.dp),
                            color = colors.groupedCard,
                            modifier = Modifier.fillMaxWidth(),
                        ) {
                            Text(
                                text = commandPreview,
                                style = GoatType.Mono,
                                color = colors.foreground,
                                maxLines = 3,
                                overflow = TextOverflow.Ellipsis,
                                modifier = Modifier.padding(12.dp),
                            )
                        }
                    }

                    InboxInlineDecisionControls(
                        item = item,
                        draftAnswer = draftAnswers[item.id].orEmpty(),
                        selectedOption = selectedOptions[item.id],
                        isInFlight = isInFlight,
                        onRespondApproval = { approve -> onRespondApproval(item, approve) },
                        onSelectOption = { option -> onSelectOption(item.id, option) },
                        onDraftAnswerChange = { value -> onDraftAnswerChange(item.id, value) },
                        onSubmitAnswer = { explicit -> onSubmitAnswer(item.id, explicit) },
                        onSnooze = { onSnooze(item.id) },
                        onUnsnooze = { onUnsnooze(item.id) },
                    )

                    Box(
                        modifier = Modifier
                            .heightIn(min = GoatLayout.MinTouchTarget)
                            .clickable(role = Role.Button, onClick = { onOpenThread(item.threadId) })
                            .padding(vertical = 4.dp),
                        contentAlignment = Alignment.CenterStart,
                    ) {
                        Text(
                            text = "Open thread",
                            style = GoatType.Caption.copy(fontWeight = FontWeight.Medium),
                            color = colors.foregroundMuted,
                        )
                    }
                }
            }
        }
    }
}

/**
 * Single-item Focus view matching `Home--inbox-focus-mode.png`:
 * Context row (`● [bot glyph] Thread · Machine` + `1 of N`), `20.dp` bordered card with
 * eyebrow + bold `18.sp` heading + detail + wrapping capsule action pills, followed by
 * `Next` + `Open thread` pills and the attachment footnote.
 */
@Composable
internal fun InboxFocusModePanel(
    item: InboxItem,
    position: Int,
    totalCount: Int,
    threadTitle: String,
    draftAnswer: String,
    selectedOption: String?,
    isInFlight: Boolean,
    onRespondApproval: (Boolean) -> Unit,
    onSelectOption: (String) -> Unit,
    onDraftAnswerChange: (String) -> Unit,
    onSubmitAnswer: (String?) -> Unit,
    onSnooze: () -> Unit,
    onUnsnooze: () -> Unit,
    onNext: () -> Unit,
    onOpenThread: () -> Unit,
) {
    val colors = GoatTheme.colors
    val cardShape = RoundedCornerShape(GoatRadius.InboxCard)

    Column(
        modifier = Modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        // Context line above card: ● [bot glyph] Clean up stale build folders · Demo Mac   1 of 2
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Box(
                modifier = Modifier
                    .size(8.dp)
                    .clip(CircleShape)
                    .background(colors.attention),
            )
            Icon(
                painter = painterResource(R.drawable.ic_goat_bots),
                contentDescription = null,
                tint = colors.foreground,
                modifier = Modifier.size(18.dp),
            )
            Text(
                text = "$threadTitle · ${item.environmentName}",
                style = GoatType.Caption.copy(fontWeight = FontWeight.Medium, fontSize = 13.sp),
                color = colors.foregroundMuted,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
            Text(
                text = "$position of $totalCount",
                style = GoatTokens.TabularNumericStyle.copy(fontSize = 13.sp),
                color = colors.foregroundMuted,
            )
        }

        // Single 20dp bordered card
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .clip(cardShape)
                .background(colors.card, cardShape)
                .border(GoatLayout.BorderWidth, colors.border, cardShape)
                .padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            when (item.kind) {
                InboxItemKind.QUESTION -> {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Icon(
                            imageVector = Icons.AutoMirrored.Outlined.HelpOutline,
                            contentDescription = null,
                            tint = colors.focus,
                            modifier = Modifier.size(15.dp),
                        )
                        Text(
                            text = "User input needed",
                            style = GoatType.Caption.copy(fontWeight = FontWeight.Medium),
                            color = colors.focus,
                        )
                    }
                    Text(
                        text = item.questionPrompt?.takeIf { it.isNotBlank() } ?: item.title,
                        style = GoatType.HeaderTitle.copy(fontWeight = FontWeight.Bold),
                        color = colors.foreground,
                    )
                    if (item.summary.isNotBlank()) {
                        Text(
                            text = item.summary,
                            style = GoatType.Body,
                            color = colors.foregroundMuted,
                        )
                    }
                }
                else -> {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.GppMaybe,
                            contentDescription = null,
                            tint = colors.attention,
                            modifier = Modifier.size(15.dp),
                        )
                        Text(
                            text = if (item.kind == InboxItemKind.DECISION) "Decision needed" else "Approval needed",
                            style = GoatType.Caption.copy(fontWeight = FontWeight.Medium),
                            color = colors.attention,
                        )
                    }
                    Text(
                        text = item.title,
                        style = GoatType.HeaderTitle.copy(fontWeight = FontWeight.Bold),
                        color = colors.foreground,
                    )
                    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        if (item.summary.isNotBlank()) {
                            Text(
                                text = item.summary,
                                style = GoatType.Body,
                                color = colors.foreground,
                            )
                        }
                        val commandPreview = item.commandPreview
                        if (!commandPreview.isNullOrBlank()) {
                            Text(
                                text = commandPreview,
                                style = GoatType.Mono,
                                color = colors.foregroundMuted,
                            )
                        }
                    }
                }
            }

            InboxInlineDecisionControls(
                item = item,
                draftAnswer = draftAnswer,
                selectedOption = selectedOption,
                isInFlight = isInFlight,
                onRespondApproval = onRespondApproval,
                onSelectOption = onSelectOption,
                onDraftAnswerChange = onDraftAnswerChange,
                onSubmitAnswer = onSubmitAnswer,
                onSnooze = onSnooze,
                onUnsnooze = onUnsnooze,
            )
        }

        // Secondary navigation row below card: [Next] [Open thread]
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            if (totalCount > 1) {
                GoatPillButton(
                    text = "Next",
                    enabled = !isInFlight,
                    onClick = onNext,
                )
            }
            GoatPillButton(
                text = "Open thread",
                onClick = onOpenThread,
            )
        }

        Text(
            text = "To answer with attachments, open the thread.",
            style = GoatType.Caption,
            color = colors.foregroundMuted,
            modifier = Modifier.padding(horizontal = 4.dp),
        )
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun InboxInlineDecisionControls(
    item: InboxItem,
    draftAnswer: String,
    selectedOption: String?,
    isInFlight: Boolean,
    onRespondApproval: (Boolean) -> Unit,
    onSelectOption: (String) -> Unit,
    onDraftAnswerChange: (String) -> Unit,
    onSubmitAnswer: (String?) -> Unit,
    onSnooze: () -> Unit,
    onUnsnooze: () -> Unit,
    onAllowSession: (() -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    when {
        item.bucket == InboxBucket.SNOOZED -> {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = "Snoozed until ${item.snoozedUntilLabel ?: "later"}",
                    style = GoatType.Caption,
                    color = colors.foregroundMuted,
                )
                GoatPillButton(
                    text = "Unsnooze",
                    icon = Icons.Outlined.NotificationsActive,
                    enabled = !isInFlight,
                    onClick = onUnsnooze,
                )
            }
        }
        item.requiresAction && item.kind == InboxItemKind.QUESTION -> {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                if (item.answerOptions.isNotEmpty()) {
                    Column(
                        modifier = Modifier
                            .fillMaxWidth()
                            .selectableGroup(),
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        item.answerOptions.forEach { option ->
                            val isSelected = selectedOption == option
                            val optionShape = RoundedCornerShape(14.dp)
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .heightIn(min = GoatLayout.MinTouchTarget)
                                    .clip(optionShape)
                                    .background(colors.screen, optionShape)
                                    .border(
                                        width = if (isSelected) 1.5.dp else GoatLayout.BorderWidth,
                                        color = if (isSelected) colors.primary else colors.border,
                                        shape = optionShape,
                                    )
                                    .selectable(
                                        selected = isSelected,
                                        enabled = !isInFlight,
                                        role = Role.RadioButton,
                                        onClick = { onSelectOption(option) },
                                    )
                                    .padding(horizontal = 14.dp, vertical = 12.dp),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Text(
                                    text = option,
                                    style = GoatType.Body.copy(
                                        fontWeight = if (isSelected) FontWeight.SemiBold else FontWeight.Medium,
                                    ),
                                    color = colors.foreground,
                                )
                            }
                        }
                    }
                }
                OutlinedTextField(
                    value = draftAnswer,
                    onValueChange = onDraftAnswerChange,
                    enabled = !isInFlight,
                    placeholder = { Text("Or type a custom answer") },
                    singleLine = true,
                    shape = RoundedCornerShape(14.dp),
                    colors = OutlinedTextFieldDefaults.colors(
                        focusedBorderColor = colors.focus,
                        unfocusedBorderColor = colors.border,
                        focusedTextColor = colors.foreground,
                        unfocusedTextColor = colors.foreground,
                    ),
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = GoatLayout.MinTouchTarget),
                )
                val canSubmit = !isInFlight && (draftAnswer.isNotBlank() || !selectedOption.isNullOrBlank())
                GoatPrimaryButton(
                    text = if (isInFlight) "Working..." else "Submit answers",
                    enabled = canSubmit,
                    fullWidth = true,
                    onClick = { onSubmitAnswer(null) },
                )
            }
        }
        item.requiresAction -> {
            val requiresBiometric = item.requiresBiometricProtection()
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                GoatPrimaryButton(
                    text = if (isInFlight) "Working..." else "Allow once",
                    icon = if (requiresBiometric) Icons.Outlined.Lock else null,
                    enabled = !isInFlight,
                    onClick = { onRespondApproval(true) },
                )
                // Fail-closed: only surface Allow session when a real session-scope handler is
                // attached and the item does not require per-action biometric verification.
                if (onAllowSession != null && !requiresBiometric) {
                    GoatPillButton(
                        text = "Allow session",
                        enabled = !isInFlight,
                        onClick = onAllowSession,
                    )
                }
                GoatPillButton(
                    text = "Decline",
                    enabled = !isInFlight,
                    onClick = { onRespondApproval(false) },
                )
                GoatPillButton(
                    text = "Snooze",
                    icon = Icons.Outlined.Snooze,
                    enabled = !isInFlight,
                    onClick = onSnooze,
                )
            }
        }
    }
}

@Composable
internal fun InboxBucketBar(
    state: InboxUiState,
    onSelectBucket: (InboxBucket?) -> Unit,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .horizontalScroll(rememberScrollState()),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        GoatFilterPill(
            label = "All",
            selected = state.selectedBucketFilter == null,
            onClick = { onSelectBucket(null) },
            count = state.allItems.size,
        )
        INBOX_BUCKET_ORDER.forEach { bucket ->
            GoatFilterPill(
                label = bucket.label,
                selected = state.selectedBucketFilter == bucket,
                onClick = { onSelectBucket(bucket) },
                count = state.countForBucket(bucket),
            )
        }
    }
}

@Composable
internal fun InboxBucketHeader(
    bucket: InboxBucket,
    count: Int,
) {
    val colors = GoatTheme.colors
    val headerColor = when (bucket) {
        InboxBucket.NEEDS_YOU -> colors.attention
        InboxBucket.RUNNING -> colors.foregroundMuted
        InboxBucket.UNREAD_DONE -> colors.foregroundMuted
        InboxBucket.SNOOZED -> colors.foregroundTertiary
    }
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(top = 6.dp, bottom = 2.dp, start = 4.dp, end = 4.dp),
        horizontalArrangement = Arrangement.SpaceBetween,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            text = bucket.label,
            style = MaterialTheme.typography.labelLarge,
            color = headerColor,
        )
        Text(
            text = count.toString(),
            style = GoatTokens.TabularNumericStyle,
            color = colors.foregroundTertiary,
        )
    }
}

@Composable
internal fun InboxItemCard(
    item: InboxItem,
    draftAnswer: String,
    isInFlight: Boolean = false,
    onOpen: () -> Unit,
    onRespond: (Boolean) -> Unit,
    onDraftAnswerChange: (String) -> Unit,
    onSubmitAnswer: (String?) -> Unit,
    onSnooze: () -> Unit,
    onUnsnooze: () -> Unit,
    onMarkRead: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val badgeSpec = inboxKindBadgeSpec(
        kind = item.kind,
        colors = colors,
        isResolved = item.resolvedLabel != null,
    )
    val isUnreadFinished = item.bucket == InboxBucket.UNREAD_DONE && !item.isRead
    val titleWeight = when {
        item.requiresAction || isUnreadFinished -> FontWeight.SemiBold
        item.isRead -> FontWeight.Normal
        else -> FontWeight.Medium
    }

    Surface(
        onClick = onOpen,
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                if (badgeSpec != null) {
                    GoatSemanticBadge(
                        label = badgeSpec.label,
                        containerColor = badgeSpec.containerColor,
                        contentColor = badgeSpec.contentColor,
                    )
                }
                Text(
                    text = item.environmentName,
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                    modifier = Modifier.weight(1f),
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                Text(
                    text = item.createdRelativeLabel,
                    style = GoatTokens.TabularNumericStyle,
                    color = colors.foregroundTertiary,
                )
            }

            Text(
                text = item.title,
                style = MaterialTheme.typography.titleMedium.copy(fontWeight = titleWeight),
                color = colors.foreground,
            )
            Text(
                text = item.summary,
                style = MaterialTheme.typography.bodyMedium,
                color = colors.foregroundMuted,
            )

            val commandPreview = item.commandPreview
            if (!commandPreview.isNullOrBlank()) {
                // Borderless recessed code well inside the card (PHIL-01: no box-in-box border soup).
                Surface(
                    shape = RoundedCornerShape(10.dp),
                    color = colors.groupedCard,
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Text(
                        text = commandPreview,
                        style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                        color = colors.foreground,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.padding(10.dp),
                    )
                }
            }

            if (item.resolvedLabel != null) {
                GoatSemanticBadge(
                    label = item.resolvedLabel,
                    containerColor = colors.groupedCard,
                    contentColor = colors.foregroundMuted,
                )
            }

            if (item.bucket == InboxBucket.SNOOZED) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Text(
                        text = "Snoozed until ${item.snoozedUntilLabel ?: "later"}",
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundTertiary,
                    )
                    Button(
                        onClick = onUnsnooze,
                        enabled = !isInFlight,
                        shape = RoundedCornerShape(12.dp),
                        colors = ButtonDefaults.buttonColors(
                            containerColor = colors.secondarySurface,
                            contentColor = colors.onSecondarySurface,
                        ),
                        elevation = ButtonDefaults.buttonElevation(0.dp, 0.dp),
                        modifier = Modifier.height(GoatTokens.MinTouchTarget),
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.NotificationsActive,
                            contentDescription = null,
                            tint = colors.onSecondarySurface,
                            modifier = Modifier.size(16.dp),
                        )
                        Text(
                            text = "Unsnooze",
                            color = colors.onSecondarySurface,
                            modifier = Modifier.padding(start = 6.dp),
                        )
                    }
                }
            } else if (item.requiresAction && item.kind == InboxItemKind.QUESTION) {
                InboxQuestionActionBlock(
                    item = item,
                    draftAnswer = draftAnswer,
                    isInFlight = isInFlight,
                    onDraftAnswerChange = onDraftAnswerChange,
                    onSubmitAnswer = onSubmitAnswer,
                    onSnooze = onSnooze,
                )
            } else if (item.requiresAction) {
                Row(
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    modifier = Modifier.padding(top = 4.dp),
                ) {
                    Button(
                        onClick = { onRespond(true) },
                        enabled = !isInFlight,
                        shape = RoundedCornerShape(12.dp),
                        colors = ButtonDefaults.buttonColors(
                            containerColor = colors.primary,
                            contentColor = colors.onPrimary,
                        ),
                        modifier = Modifier.height(GoatTokens.MinTouchTarget),
                    ) {
                        if (item.requiresBiometricProtection()) {
                            Icon(
                                imageVector = Icons.Outlined.Lock,
                                contentDescription = null,
                                tint = colors.onPrimary,
                                modifier = Modifier
                                    .padding(end = 6.dp)
                                    .size(15.dp),
                            )
                        }
                        Text(text = if (isInFlight) "Working..." else "Allow once")
                    }
                    Button(
                        onClick = { onRespond(false) },
                        enabled = !isInFlight,
                        shape = RoundedCornerShape(12.dp),
                        colors = ButtonDefaults.buttonColors(
                            containerColor = colors.secondarySurface,
                            contentColor = colors.onSecondarySurface,
                        ),
                        elevation = ButtonDefaults.buttonElevation(0.dp, 0.dp),
                        modifier = Modifier.height(GoatTokens.MinTouchTarget),
                    ) {
                        Text(text = "Decline", color = colors.onSecondarySurface)
                    }
                    Button(
                        onClick = onSnooze,
                        enabled = !isInFlight,
                        shape = RoundedCornerShape(12.dp),
                        colors = ButtonDefaults.buttonColors(
                            containerColor = colors.secondarySurface,
                            contentColor = colors.foregroundMuted,
                        ),
                        elevation = ButtonDefaults.buttonElevation(0.dp, 0.dp),
                        contentPadding = PaddingValues(0.dp),
                        modifier = Modifier
                            .size(GoatTokens.MinTouchTarget)
                            .widthIn(min = GoatTokens.MinTouchTarget)
                            .semantics { contentDescription = "Snooze item" },
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.Snooze,
                            contentDescription = null,
                            tint = colors.foregroundMuted,
                            modifier = Modifier.size(18.dp),
                        )
                    }
                }
            } else if (item.bucket == InboxBucket.UNREAD_DONE && !item.isRead) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Button(
                        onClick = onMarkRead,
                        enabled = !isInFlight,
                        shape = RoundedCornerShape(12.dp),
                        colors = ButtonDefaults.buttonColors(
                            containerColor = colors.secondarySurface,
                            contentColor = colors.onSecondarySurface,
                        ),
                        elevation = ButtonDefaults.buttonElevation(0.dp, 0.dp),
                        modifier = Modifier.height(GoatTokens.MinTouchTarget),
                    ) {
                        Text(text = "Mark read", color = colors.onSecondarySurface)
                    }
                    Button(
                        onClick = onSnooze,
                        enabled = !isInFlight,
                        shape = RoundedCornerShape(12.dp),
                        colors = ButtonDefaults.buttonColors(
                            containerColor = colors.secondarySurface,
                            contentColor = colors.onSecondarySurface,
                        ),
                        elevation = ButtonDefaults.buttonElevation(0.dp, 0.dp),
                        modifier = Modifier.height(GoatTokens.MinTouchTarget),
                    ) {
                        Text(text = "Snooze", color = colors.onSecondarySurface)
                    }
                }
            }
        }
    }
}

@Composable
private fun InboxQuestionActionBlock(
    item: InboxItem,
    draftAnswer: String,
    isInFlight: Boolean,
    onDraftAnswerChange: (String) -> Unit,
    onSubmitAnswer: (String?) -> Unit,
    onSnooze: () -> Unit,
) {
    val colors = GoatTheme.colors
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        if (item.answerOptions.isNotEmpty()) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .horizontalScroll(rememberScrollState()),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                item.answerOptions.forEach { option ->
                    Button(
                        onClick = { onSubmitAnswer(option) },
                        enabled = !isInFlight,
                        shape = RoundedCornerShape(12.dp),
                        colors = ButtonDefaults.buttonColors(
                            containerColor = colors.secondarySurface,
                            contentColor = colors.onSecondarySurface,
                        ),
                        elevation = ButtonDefaults.buttonElevation(0.dp, 0.dp),
                        modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                    ) {
                        Text(
                            text = option,
                            color = colors.onSecondarySurface,
                            style = MaterialTheme.typography.labelMedium,
                        )
                    }
                }
            }
        }
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            OutlinedTextField(
                value = draftAnswer,
                onValueChange = onDraftAnswerChange,
                enabled = !isInFlight,
                placeholder = { Text("Or type a custom answer") },
                singleLine = true,
                colors = OutlinedTextFieldDefaults.colors(
                    focusedBorderColor = colors.focus,
                    unfocusedBorderColor = colors.border,
                    focusedTextColor = colors.foreground,
                    unfocusedTextColor = colors.foreground,
                ),
                modifier = Modifier
                    .weight(1f)
                    .heightIn(min = GoatTokens.MinTouchTarget),
            )
            Button(
                onClick = { onSubmitAnswer(null) },
                enabled = !isInFlight,
                shape = RoundedCornerShape(12.dp),
                colors = ButtonDefaults.buttonColors(
                    containerColor = colors.primary,
                    contentColor = colors.onPrimary,
                ),
                modifier = Modifier.height(GoatTokens.MinTouchTarget),
            ) {
                Text(text = "Submit")
            }
            Button(
                onClick = onSnooze,
                enabled = !isInFlight,
                shape = RoundedCornerShape(12.dp),
                colors = ButtonDefaults.buttonColors(
                    containerColor = colors.secondarySurface,
                    contentColor = colors.foregroundMuted,
                ),
                elevation = ButtonDefaults.buttonElevation(0.dp, 0.dp),
                contentPadding = PaddingValues(0.dp),
                modifier = Modifier
                    .size(GoatTokens.MinTouchTarget)
                    .widthIn(min = GoatTokens.MinTouchTarget)
                    .semantics { contentDescription = "Snooze question" },
            ) {
                Icon(
                    imageVector = Icons.Outlined.Snooze,
                    contentDescription = null,
                    tint = colors.foregroundMuted,
                    modifier = Modifier.size(18.dp),
                )
            }
        }
    }
}
