package si.goat.mobile.features.threads.board

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.R
import si.goat.mobile.features.liveview.overlay.resolve
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/**
 * Board overview card (RN MobileBoardOverview.tsx:54-163) in the iOS inset-grouped shape
 * (apps/mobile-ios ThreadBoardScreenView.swift:189-299): Goal, Outcomes and Members in one 24dp card split by
 * hairlines, with Add outcome, the read-only notice and the plan conflict Try again from RN.
 */
@Composable
internal fun BoardOverviewCard(
    state: ThreadBoardUiState,
    viewModel: ThreadBoardViewModel,
    onOpenEvent: (Long) -> Unit,
) {
    val plan = state.plan
    BoardCard(radius = GoatTokens.PairingCardRadius) {
        BoardCardSection {
            BoardSectionLabel(stringResource(R.string.w11f_board_goal))
            plan.goal?.title?.takeIf { it.isNotEmpty() }?.let { BoardText(it, BoardType.SectionTitle) }
            plan.goal?.line?.takeIf { it.isNotEmpty() }?.let { BoardText(it, BoardType.Caption, muted = true) }
        }
        BoardHairline()
        BoardCardSection(spacing = 8.dp) {
            BoardSectionLabel(stringResource(R.string.w11f_board_outcomes))
            state.visibleOutcomes.forEach { outcome -> OutcomeRow(outcome, onOpenEvent) }
            if (state.showsAllOutcomesButton) {
                BoardTextButton(stringResource(R.string.w11f_board_show_all_outcomes), onClick = viewModel::expandOutcomes)
            }
            if (plan.isReadOnly) {
                BoardText(BOARD_READ_ONLY_MESSAGE.resolve(), BoardType.Caption, muted = true)
            } else if (state.showsAddOutcome) {
                AddOutcomeRow(state, viewModel)
            }
        }
        val members = state.visibleMembers
        if (members.isNotEmpty()) {
            BoardHairline()
            BoardCardSection(spacing = 6.dp) {
                BoardSectionLabel(stringResource(R.string.w11f_board_members))
                members.forEach { MemberRow(it, state.threadTitles[it.threadKey]) }
                if (state.hasMoreMembers || state.canCollapseMembers) {
                    MembersWindowControlsRow(state, viewModel)
                }
            }
        }
        if (state.showsPlanTryAgain) {
            BoardHairline()
            BoardCardSection {
                state.planConflictMessage?.let { BoardText(it.resolve(), BoardType.Caption) }
                BoardTextButton(stringResource(R.string.w11f_board_try_again), onClick = viewModel::retryPlan)
            }
        }
    }
}

/**
 * Virtualized card-slice overview items emitted directly into [LazyColumn] (iOS Build 19 `seq 844`
 * parity: zero eager `Column` loops over unbounded member rosters).
 */
internal fun LazyListScope.boardOverviewItems(
    state: ThreadBoardUiState,
    viewModel: ThreadBoardViewModel,
    onOpenEvent: (Long) -> Unit,
    spaced: Boolean = false,
) {
    val plan = state.plan
    item(key = "overview-goal") {
        val colors = GoatTheme.colors
        Column(
            Modifier
                .fillMaxWidth()
                .background(colors.card, RoundedCornerShape(topStart = GoatTokens.PairingCardRadius, topEnd = GoatTokens.PairingCardRadius))
                .padding(14.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            BoardSectionLabel(stringResource(R.string.w11f_board_goal))
            plan.goal?.title?.takeIf { it.isNotEmpty() }?.let { BoardText(it, BoardType.SectionTitle) }
            plan.goal?.line?.takeIf { it.isNotEmpty() }?.let { BoardText(it, BoardType.Caption, muted = true) }
        }
    }
    item(key = "overview-outcomes-head") {
        Column(Modifier.fillMaxWidth().background(GoatTheme.colors.card)) {
            BoardHairline()
            Box(Modifier.fillMaxWidth().padding(start = 14.dp, end = 14.dp, top = 14.dp, bottom = 6.dp)) {
                BoardSectionLabel(stringResource(R.string.w11f_board_outcomes))
            }
        }
    }
    items(state.visibleOutcomes, key = { "overview-outcome:${it.id}" }) { outcome ->
        Box(
            Modifier
                .fillMaxWidth()
                .background(GoatTheme.colors.card)
                .padding(horizontal = 14.dp, vertical = 4.dp),
        ) {
            OutcomeRow(outcome, onOpenEvent)
        }
    }
    item(key = "overview-outcomes-tail") {
        Column(
            Modifier
                .fillMaxWidth()
                .background(GoatTheme.colors.card)
                .padding(start = 14.dp, end = 14.dp, top = 4.dp, bottom = 14.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            if (state.showsAllOutcomesButton) {
                BoardTextButton(stringResource(R.string.w11f_board_show_all_outcomes), onClick = viewModel::expandOutcomes)
            }
            if (plan.isReadOnly) {
                BoardText(BOARD_READ_ONLY_MESSAGE.resolve(), BoardType.Caption, muted = true)
            } else if (state.showsAddOutcome) {
                AddOutcomeRow(state, viewModel)
            }
        }
    }
    if (state.visibleMembers.isNotEmpty()) {
        item(key = "overview-members-head") {
            Column(Modifier.fillMaxWidth().background(GoatTheme.colors.card)) {
                BoardHairline()
                Row(
                    Modifier.fillMaxWidth().padding(start = 14.dp, end = 14.dp, top = 14.dp, bottom = 6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    BoardSectionLabel(stringResource(R.string.w11f_board_members))
                    BoardText(state.activeMembers.size.toString(), BoardType.Badge, muted = true)
                }
            }
        }
        items(state.visibleMembers, key = { "overview-member:${it.memberId}" }) { member ->
            Box(
                Modifier
                    .fillMaxWidth()
                    .background(GoatTheme.colors.card)
                    .padding(horizontal = 14.dp, vertical = 3.dp),
            ) {
                MemberRow(member, state.threadTitles[member.threadKey])
            }
        }
        if (state.hasMoreMembers || state.canCollapseMembers) {
            item(key = "overview-members-controls") {
                Box(
                    Modifier
                        .fillMaxWidth()
                        .background(GoatTheme.colors.card)
                        .padding(horizontal = 6.dp, vertical = 4.dp),
                ) {
                    MembersWindowControlsRow(state, viewModel)
                }
            }
        }
    }
    if (state.showsPlanTryAgain) {
        item(key = "overview-plan-retry") {
            Column(Modifier.fillMaxWidth().background(GoatTheme.colors.card)) {
                BoardHairline()
                BoardCardSection {
                    state.planConflictMessage?.let { BoardText(it.resolve(), BoardType.Caption) }
                    BoardTextButton(stringResource(R.string.w11f_board_try_again), onClick = viewModel::retryPlan)
                }
            }
        }
    }
    item(key = "overview-foot") {
        Column(Modifier.fillMaxWidth()) {
            Box(
                Modifier
                    .fillMaxWidth()
                    .height(GoatTokens.PairingCardRadius)
                    .background(
                        GoatTheme.colors.card,
                        RoundedCornerShape(bottomStart = GoatTokens.PairingCardRadius, bottomEnd = GoatTokens.PairingCardRadius),
                    ),
            )
            if (spaced) Spacer(Modifier.height(12.dp))
        }
    }
}

@Composable
private fun MembersWindowControlsRow(
    state: ThreadBoardUiState,
    viewModel: ThreadBoardViewModel,
) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        if (state.hasMoreMembers) {
            val nextBatch = minOf(BOARD_MEMBER_PAGE_SIZE, state.remainingMembersCount)
            BoardTextButton(
                label = stringResource(R.string.w11f_board_show_more_members, nextBatch, state.remainingMembersCount),
                onClick = viewModel::showMoreMembers,
            )
            if (state.remainingMembersCount > nextBatch) {
                BoardTextButton(
                    label = stringResource(R.string.w11f_board_show_all_members),
                    muted = true,
                    onClick = viewModel::showAllMembers,
                )
            }
        }
        if (state.canCollapseMembers) {
            BoardTextButton(
                label = stringResource(R.string.w11f_board_show_fewer_members),
                muted = true,
                onClick = viewModel::showFewerMembers,
            )
        }
    }
}

@Composable
private fun OutcomeRow(outcome: BoardOutcome, onOpenEvent: (Long) -> Unit) {
    val colors = GoatTheme.colors
    val status = outcome.status ?: BoardOutcomeStatus.WAITING
    val hot = status == BoardOutcomeStatus.WORKING || status == BoardOutcomeStatus.NEEDS_YOU
    val statusLabel = boardOutcomeStatusLabel(status).resolve()
    val meta = buildList {
        add(statusLabel)
        outcome.channel?.removePrefix("#")?.takeIf { it.isNotEmpty() }?.let { add("#$it") }
        outcome.hostNames.forEach { add("@$it") }
    }.joinToString(" · ")
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        StatusDot(if (status == BoardOutcomeStatus.NEEDS_YOU) colors.attention else if (hot) colors.foreground else colors.foregroundTertiary, 7.dp)
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            BoardText(outcome.text, BoardType.Caption)
            BoardText(meta, BoardType.Badge, color = if (hot) colors.focus else colors.foregroundMuted)
        }
        outcome.latestSeq?.let { seq ->
            BoardTextButton("#$seq", description = stringResource(R.string.w11f_board_go_to_seq, seq), muted = true, onClick = { onOpenEvent(seq) })
        }
    }
}

@Composable
private fun AddOutcomeRow(state: ThreadBoardUiState, viewModel: ThreadBoardViewModel) {
    val addOutcomeLabel = stringResource(R.string.w11f_board_add_outcome)
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        BoardInlineField(
            value = state.outcomeDraft,
            onValueChange = viewModel::updateOutcomeDraft,
            placeholder = addOutcomeLabel,
            enabled = !state.planSaving,
            modifier = Modifier.weight(1f),
        )
        BoardTextButton(addOutcomeLabel, enabled = state.canAddOutcome, onClick = viewModel::addOutcome)
    }
}

@Composable
private fun MemberRow(member: BoardMembership, title: String?) {
    val colors = GoatTheme.colors
    val status = boardMemberStatus(member)
    val name = title?.takeIf { it.isNotEmpty() } ?: boardMemberAlias(member) ?: member.threadKey
    Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            BoardText(name, BoardType.CaptionMedium, modifier = Modifier.weight(1f), maxLines = 1)
            StatusDot(if (status == BoardMemberStatus.WORKING) colors.foreground else colors.foregroundTertiary, 6.dp)
            BoardText(
                boardMemberStatusLabel(status).resolve(),
                BoardType.Badge,
                color = if (status == BoardMemberStatus.WORKING) colors.focus else colors.foregroundMuted,
            )
        }
        val meta = buildList {
            member.hostName?.takeIf { it.isNotEmpty() }?.let { add("@$it") }
            member.channels.forEach { add("#$it") }
            if (member.lastReadSeq > 0) add("r#" + member.lastReadSeq)
        }
        if (meta.isNotEmpty()) BoardText(meta.joinToString(" · "), BoardType.Badge, muted = true)
    }
}

// region Shared iOS-shaped pieces for the board (GoatTokens.swift Typography/Layout, goatCardStyle)

internal enum class BoardType(val size: Int, val weight: FontWeight) {
    HeaderTitle(18, FontWeight.SemiBold),
    SectionTitle(15, FontWeight.SemiBold),
    Body(15, FontWeight.Normal),
    Caption(13, FontWeight.Normal),
    CaptionMedium(13, FontWeight.Medium),
    CaptionStrong(13, FontWeight.SemiBold),
    Badge(12, FontWeight.SemiBold),
}

internal fun boardTextStyle(type: BoardType): TextStyle =
    TextStyle(fontSize = type.size.sp, fontWeight = type.weight, lineHeight = (type.size + 5).sp)

@Composable
internal fun BoardText(
    text: String,
    type: BoardType,
    modifier: Modifier = Modifier,
    muted: Boolean = false,
    color: Color? = null,
    maxLines: Int = Int.MAX_VALUE,
) {
    val colors = GoatTheme.colors
    Text(
        text = text,
        style = boardTextStyle(type),
        color = color ?: if (muted) colors.foregroundMuted else colors.foreground,
        maxLines = maxLines,
        overflow = TextOverflow.Ellipsis,
        modifier = modifier,
    )
}

@Composable
internal fun BoardSectionLabel(text: String) = BoardText(text, BoardType.Badge, muted = true)

/** goatCardStyle: card fill, continuous-ish rounded rect, border stroke. */
@Composable
internal fun BoardCard(radius: Dp = GoatTokens.CardRadius, modifier: Modifier = Modifier, content: @Composable ColumnScope.() -> Unit) {
    val colors = GoatTheme.colors
    Surface(
        modifier = modifier.fillMaxWidth(),
        shape = RoundedCornerShape(radius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
    ) {
        Column(content = content)
    }
}

@Composable
internal fun BoardCardSection(spacing: Dp = 4.dp, content: @Composable ColumnScope.() -> Unit) {
    Column(Modifier.fillMaxWidth().padding(14.dp), verticalArrangement = Arrangement.spacedBy(spacing), content = content)
}

@Composable
internal fun BoardHairline() {
    HorizontalDivider(thickness = Dp.Hairline, color = GoatTheme.colors.divider)
}

@Composable
internal fun StatusDot(color: Color, size: Dp) {
    Box(Modifier.size(size).background(color, CircleShape))
}

/** iOS plain text button: caption semibold, 48dp minimum target, dimmed when disabled. */
@Composable
internal fun BoardTextButton(
    label: String,
    modifier: Modifier = Modifier,
    description: String = label,
    enabled: Boolean = true,
    muted: Boolean = false,
    danger: Boolean = false,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    Box(
        modifier = modifier
            .heightIn(min = GoatTokens.MinTouchTarget)
            .widthIn(min = GoatTokens.MinTouchTarget)
            .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
            .semantics { contentDescription = description }
            .padding(horizontal = 8.dp),
        contentAlignment = Alignment.CenterStart,
    ) {
        BoardText(
            label,
            if (muted) BoardType.Badge else BoardType.CaptionStrong,
            color = when {
                !enabled -> colors.foregroundTertiary
                danger -> colors.danger
                muted -> colors.foregroundMuted
                else -> colors.foreground
            },
            maxLines = 1,
        )
    }
}

/** A plain single-line field inside a hairline 12dp capsule-ish box, as the iOS board text fields. */
@Composable
internal fun BoardInlineField(
    value: String,
    onValueChange: (String) -> Unit,
    placeholder: String,
    enabled: Boolean,
    modifier: Modifier = Modifier,
    description: String = placeholder,
) {
    val colors = GoatTheme.colors
    BasicTextField(
        value = value,
        onValueChange = onValueChange,
        enabled = enabled,
        singleLine = true,
        textStyle = boardTextStyle(BoardType.Body).copy(color = colors.foreground),
        cursorBrush = SolidColor(colors.foreground),
        modifier = modifier
            .heightIn(min = GoatTokens.MinTouchTarget)
            .semantics { contentDescription = description },
        decorationBox = { inner ->
            Box(
                Modifier
                    .fillMaxWidth()
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .background(colors.screen, RoundedCornerShape(12.dp))
                    .padding(horizontal = 12.dp),
                contentAlignment = Alignment.CenterStart,
            ) {
                if (value.isEmpty()) BoardText(placeholder, BoardType.Body, color = colors.foregroundTertiary, maxLines = 1)
                inner()
            }
        },
    )
}

// endregion
