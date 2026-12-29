package si.goat.mobile.features.threads.board

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.ArrowUpward
import androidx.compose.material.icons.rounded.Pause
import androidx.compose.material.icons.rounded.PlayArrow
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.features.liveview.overlay.resolve
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/**
 * Quick steer (RN MobileBoardSteer.tsx:93-185) in the iOS composer footer shape (ThreadBoardScreenView.swift:585-693):
 * recipient capsules, the departed notice, and one card holding Hold/Resume, the draft and a round send button.
 */
@Composable
internal fun QuickSteer(state: ThreadBoardUiState, viewModel: ThreadBoardViewModel) {
    val colors = GoatTheme.colors
    val recipientId = steerRecipientId(state.recipient)
    BoardHairline()
    Column(
        Modifier.fillMaxWidth().background(colors.screen).padding(horizontal = GoatTokens.HeaderEdgePadding, vertical = 10.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        BoardSectionLabel(stringResource(R.string.w11f_board_quick_steer))
        if (state.visibleRecipientIds.isNotEmpty()) {
            LazyRow(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(6.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                items(state.visibleRecipientIds, key = { "recip:$it" }) { memberId ->
                    RecipientCapsule(state.memberName(memberId), state.selectedMemberId == memberId) {
                        viewModel.selectMember(memberId)
                    }
                }
                if (state.hasMoreRecipients) {
                    item(key = "recip-load-more") {
                        RecipientCapsule(
                            label = stringResource(R.string.w11f_board_load_more_recipients, state.remainingRecipientsCount),
                            selected = false,
                            onClick = viewModel::showMoreRecipients,
                        )
                    }
                }
            }
        }
        state.departedNotice?.let {
            BoardText(it.resolve(), BoardType.Caption, muted = true, modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite })
        }
        Row(
            Modifier.fillMaxWidth()
                .background(colors.card, RoundedCornerShape(GoatTokens.CardRadius))
                .padding(horizontal = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            HoldToggle(held = state.steer.held, enabled = state.canToggleHold, onToggle = viewModel::toggleHold)
            RecipientCapsule(
                label = if (java.util.Locale.getDefault().language.equals("ko", ignoreCase = true)) "긴급" else "Urgent",
                selected = state.steer.urgent,
                onClick = viewModel::toggleUrgent,
            )
            SteerField(state, recipientId, viewModel, Modifier.weight(1f))
            SendButton(state, viewModel::post)
        }
        if (state.steer.held) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                Icon(Icons.Rounded.Pause, contentDescription = null, tint = colors.foregroundMuted, modifier = Modifier.size(14.dp))
                BoardText(BOARD_STEER_HELD_NOTICE.resolve(), BoardType.Caption, muted = true)
            }
        }
        if (state.showsTryAgain) {
            BoardTextButton(stringResource(R.string.w11f_board_try_again), enabled = state.writable && !state.steer.held, onClick = viewModel::retry)
        }
    }
}

/** ThreadBoardScreenView.swift:670-693: selected recipients get the row-selected capsule and semibold text. */
@Composable
private fun RecipientCapsule(label: String, selected: Boolean, onClick: () -> Unit) {
    val colors = GoatTheme.colors
    Box(
        Modifier
            .heightIn(min = GoatTokens.MinTouchTarget)
            .widthIn(min = GoatTokens.MinTouchTarget)
            .background(if (selected) colors.secondarySurface else Color.Transparent, CircleShape)
            .clickable(role = Role.Button, onClick = onClick)
            .semantics { this.selected = selected; contentDescription = label }
            .padding(horizontal = 12.dp),
        contentAlignment = Alignment.Center,
    ) {
        BoardText(
            label,
            if (selected) BoardType.Badge else BoardType.Caption,
            color = if (selected) colors.foreground else colors.foregroundMuted,
            maxLines = 1,
        )
    }
}

/** RN Hold/Resume, placed where iOS keeps its composer toggle. */
@Composable
private fun HoldToggle(held: Boolean, enabled: Boolean, onToggle: () -> Unit) {
    val colors = GoatTheme.colors
    val label = stringResource(if (held) R.string.w11f_board_resume else R.string.w11f_board_hold)
    val tint = when {
        !enabled -> colors.foregroundTertiary
        held -> colors.attention
        else -> colors.foregroundMuted
    }
    Row(
        Modifier
            .heightIn(min = GoatTokens.MinTouchTarget)
            .clickable(enabled = enabled, role = Role.Button, onClick = onToggle)
            .semantics { contentDescription = label }
            .padding(horizontal = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Icon(
            if (held) Icons.Rounded.PlayArrow else Icons.Rounded.Pause,
            contentDescription = null,
            tint = tint,
            modifier = Modifier.size(16.dp),
        )
        BoardText(label, BoardType.Badge, color = tint)
    }
}

@Composable
private fun SteerField(state: ThreadBoardUiState, recipientId: String?, viewModel: ThreadBoardViewModel, modifier: Modifier) {
    val colors = GoatTheme.colors
    val guidance = stringResource(R.string.w11f_board_send_guidance_to, recipientId?.let(state::memberName) ?: "")
    val placeholder = stringResource(R.string.w11f_board_steer_placeholder)
    BasicTextField(
        value = state.draft,
        onValueChange = viewModel::updateDraft,
        enabled = state.writable && recipientId != null,
        maxLines = 4,
        textStyle = boardTextStyle(BoardType.Body).copy(color = colors.foreground),
        cursorBrush = SolidColor(colors.foreground),
        keyboardOptions = KeyboardOptions(imeAction = ImeAction.Send),
        keyboardActions = KeyboardActions(onSend = { viewModel.post() }),
        modifier = modifier.heightIn(min = GoatTokens.MinTouchTarget).semantics { contentDescription = guidance },
        decorationBox = { inner ->
            Box(Modifier.heightIn(min = GoatTokens.MinTouchTarget).padding(vertical = 10.dp), contentAlignment = Alignment.CenterStart) {
                if (state.draft.isEmpty()) BoardText(placeholder, BoardType.Body, color = colors.foregroundTertiary, maxLines = 1)
                inner()
            }
        },
    )
}

/** ThreadBoardScreenView.swift:632-656: a 34dp primary circle with an up arrow, a spinner while sending. */
@Composable
private fun SendButton(state: ThreadBoardUiState, onSend: () -> Unit) {
    val colors = GoatTheme.colors
    val label = stringResource(if (state.sending) R.string.w11f_board_sending else R.string.w11f_board_send)
    Box(
        Modifier
            .size(GoatTokens.MinTouchTarget)
            .clickable(enabled = state.canSend, role = Role.Button, onClick = onSend)
            .semantics { contentDescription = label },
        contentAlignment = Alignment.Center,
    ) {
        Box(
            Modifier.size(34.dp).alpha(if (state.canSend || state.sending) 1f else 0.35f).background(colors.primary, CircleShape),
            contentAlignment = Alignment.Center,
        ) {
            if (state.sending) {
                CircularProgressIndicator(color = colors.onPrimary, strokeWidth = 2.dp, modifier = Modifier.size(16.dp))
            } else {
                Icon(Icons.Rounded.ArrowUpward, contentDescription = null, tint = colors.onPrimary, modifier = Modifier.size(18.dp))
            }
        }
    }
}
