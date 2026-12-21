package si.goat.mobile.features.bots.chat

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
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
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.MaterialTheme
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
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/** Round lettered choice badge matching RN `GoatBotChoiceBadge` (`GoatBotMessageParts.tsx:444-466`). */
@Composable
private fun GoatBotChoiceBadge(
    letter: String,
    chosen: Boolean = false,
) {
    val colors = GoatTheme.colors
    Box(
        modifier = Modifier
            .size(26.dp)
            .clip(CircleShape)
            .then(
                if (chosen) {
                    Modifier.background(colors.primary)
                } else {
                    Modifier.border(GoatTokens.BorderWidth, colors.foregroundMuted, CircleShape)
                },
            ),
        contentAlignment = Alignment.Center,
    ) {
        Text(
            text = letter,
            style = MaterialTheme.typography.labelMedium.copy(
                fontSize = 12.sp,
                fontWeight = FontWeight.SemiBold,
            ),
            color = if (chosen) colors.onPrimary else colors.foregroundMuted,
        )
    }
}

/**
 * Interactive bot question card matching RN `GoatBotQuestionCard` (`GoatBotMessageParts.tsx:473-562`):
 * - Lettered choice rows (`A`, `B`, ...) with `48dp` touch targets
 * - Interactive `"Something else"` row revealing inline freeform answer submission (and optional
 *   composer handoff via [onSomethingElse])
 * - Answered state preserving the chosen badge & text (or custom freeform answer) cleanly
 */
@Composable
internal fun GoatBotQuestionCard(
    entry: GoatBotEntry.Bot,
    canAnswer: Boolean,
    onAnswer: (Int) -> Unit,
    onAnswerFreeform: ((String) -> Unit)? = null,
    onSomethingElse: (() -> Unit)? = null,
    isSending: Boolean = false,
) {
    val colors = GoatTheme.colors
    val answerIndex = entry.answerIndex
    val picked = answerIndex?.let { index -> entry.options.getOrNull(index) }
    val customAnswered = entry.answeredText?.takeIf { it.isNotBlank() }
    val open = picked == null && customAnswered == null
    var freeformOpen by remember(entry.id) { mutableStateOf(false) }
    var freeformText by remember(entry.id) { mutableStateOf("") }
    // Clear and close the freeform draft only after the answer actually lands (never on RPC error).
    LaunchedEffect(open) {
        if (!open) {
            freeformText = ""
            freeformOpen = false
        }
    }

    GoatBotInsetCard(
        modifier = if (open) {
            Modifier.semantics { contentDescription = GoatBotQuestionCopy.CHOICES }
        } else {
            Modifier
        },
    ) {
        if (answerIndex != null && picked != null) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .semantics(mergeDescendants = true) {
                        contentDescription = GoatBotQuestionCopy.answeredLabel(answerIndex, picked, sending = isSending)
                    },
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                GoatBotChoiceBadge(letter = GoatBotQuestionCopy.choiceLetter(answerIndex), chosen = true)
                Text(
                    text = picked,
                    style = MaterialTheme.typography.bodyLarge,
                    color = colors.foreground,
                    modifier = Modifier.weight(1f),
                )
                if (isSending) {
                    Text(
                        text = GoatBotQuestionCopy.SENDING,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                    )
                }
            }
        } else if (customAnswered != null) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .semantics(mergeDescendants = true) {
                        contentDescription = "You answered: $customAnswered"
                    },
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                GoatBotChoiceBadge(letter = GoatBotQuestionCopy.choiceLetter(entry.options.size), chosen = true)
                Text(
                    text = customAnswered,
                    style = MaterialTheme.typography.bodyLarge,
                    color = colors.foreground,
                    modifier = Modifier.weight(1f),
                )
            }
        } else {
            entry.options.forEachIndexed { index, option ->
                val letter = GoatBotQuestionCopy.choiceLetter(index)
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = GoatTokens.MinTouchTarget)
                        .clip(RoundedCornerShape(12.dp))
                        .alpha(if (canAnswer) 1f else 0.5f)
                        .clickable(enabled = canAnswer, role = Role.Button) { onAnswer(index) }
                        .semantics(mergeDescendants = true) {
                            contentDescription = GoatBotQuestionCopy.choiceLabel(index, option)
                        }
                        .padding(horizontal = 6.dp, vertical = 6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    GoatBotChoiceBadge(letter = letter)
                    Text(
                        text = option,
                        style = MaterialTheme.typography.bodyLarge,
                        color = colors.foreground,
                        modifier = Modifier.weight(1f),
                    )
                }
            }
            val otherLetter = GoatBotQuestionCopy.choiceLetter(entry.options.size)
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .clip(RoundedCornerShape(12.dp))
                    .alpha(if (canAnswer) 1f else 0.5f)
                    .clickable(enabled = canAnswer, role = Role.Button) {
                        if (onAnswerFreeform != null) {
                            freeformOpen = !freeformOpen
                        } else {
                            onSomethingElse?.invoke()
                        }
                    }
                    .semantics(mergeDescendants = true) {
                        contentDescription = "${GoatBotQuestionCopy.SOMETHING_ELSE}. ${GoatBotQuestionCopy.SOMETHING_ELSE_HINT}"
                    }
                    .padding(horizontal = 6.dp, vertical = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                GoatBotChoiceBadge(letter = otherLetter, chosen = freeformOpen)
                Text(
                    text = GoatBotQuestionCopy.SOMETHING_ELSE,
                    style = MaterialTheme.typography.bodyLarge,
                    color = colors.foregroundMuted,
                    modifier = Modifier.weight(1f),
                )
            }
            if (freeformOpen && onAnswerFreeform != null) {
                val canSubmitCustom = canAnswer && !isSending && freeformText.trim().isNotEmpty()
                val submitCustom: () -> Unit = {
                    val trimmed = freeformText.trim()
                    if (canAnswer && !isSending && trimmed.isNotEmpty()) {
                        onAnswerFreeform(trimmed)
                    }
                }
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(top = 4.dp),
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    // INV-03: Flat tonal inner well without nested pill/field border inside bordered GoatBotInsetCard.
                    Box(
                        modifier = Modifier
                            .fillMaxWidth()
                            .heightIn(min = GoatTokens.MinTouchTarget)
                            .clip(RoundedCornerShape(12.dp))
                            .background(colors.card)
                            .padding(horizontal = 12.dp, vertical = 10.dp),
                        contentAlignment = Alignment.CenterStart,
                    ) {
                        if (freeformText.isEmpty()) {
                            Text(
                                text = GoatBotQuestionCopy.SOMETHING_ELSE_HINT,
                                style = MaterialTheme.typography.bodySmall,
                                color = colors.foregroundMuted,
                            )
                        }
                        BasicTextField(
                            value = freeformText,
                            onValueChange = { freeformText = it },
                            enabled = canAnswer && !isSending,
                            singleLine = true,
                            textStyle = MaterialTheme.typography.bodyMedium.copy(color = colors.foreground),
                            cursorBrush = SolidColor(colors.foreground),
                            keyboardOptions = KeyboardOptions(imeAction = ImeAction.Send),
                            keyboardActions = KeyboardActions(onSend = { submitCustom() }),
                            modifier = Modifier
                                .fillMaxWidth()
                                .semantics { contentDescription = "Custom answer" },
                        )
                    }
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.End,
                    ) {
                        TextButton(
                            onClick = submitCustom,
                            enabled = canSubmitCustom,
                            modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                            colors = ButtonDefaults.textButtonColors(
                                contentColor = colors.foreground,
                                disabledContentColor = colors.foregroundMuted,
                            ),
                        ) {
                            Text(
                                text = if (isSending) GoatBotQuestionCopy.SENDING else "Send answer",
                                style = MaterialTheme.typography.labelLarge,
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
internal fun GoatBotApprovalCard(
    entry: GoatBotEntry.Approval,
    respondingApprovalId: String?,
    closed: Boolean,
    onRespond: (String) -> Unit,
) {
    val colors = GoatTheme.colors
    val request = entry.request
    val presentation = request.presentation
    val responding = respondingApprovalId == request.requestId
    GoatBotInsetCard {
        Text(
            text = presentation.badge,
            style = MaterialTheme.typography.labelMedium,
            color = colors.foregroundMuted,
        )
        Text(
            text = presentation.title,
            style = MaterialTheme.typography.titleMedium,
            color = colors.foreground,
        )
        if (request.detail.isNotBlank()) {
            Text(
                text = request.detail,
                style = MaterialTheme.typography.bodyMedium,
                color = colors.foreground,
            )
        }
        if (request.reason.isNotBlank()) {
            Text(
                text = request.reason,
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
            )
        }
        if (closed) {
            Text(
                text = GoatBotApprovalCopy.CLOSED_TITLE,
                style = MaterialTheme.typography.titleMedium,
                color = colors.foreground,
            )
            Text(
                text = GoatBotApprovalCopy.CLOSED_DETAIL,
                style = MaterialTheme.typography.bodyMedium,
                color = colors.foregroundMuted,
            )
        } else {
            if (responding) {
                Text(
                    text = GoatBotApprovalCopy.RESPONDING,
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                )
            }
            request.effectiveOptions.forEach { option ->
                TextButton(
                    onClick = { onRespond(option.id) },
                    enabled = respondingApprovalId == null,
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = GoatTokens.MinTouchTarget),
                    colors = ButtonDefaults.textButtonColors(
                        contentColor = colors.foreground,
                        disabledContentColor = colors.foregroundMuted,
                    ),
                ) {
                    Text(
                        text = option.label,
                        style = MaterialTheme.typography.labelLarge,
                        modifier = Modifier.fillMaxWidth(),
                        textAlign = TextAlign.Start,
                    )
                }
            }
        }
    }
}

@Composable
internal fun GoatBotProposalCard(
    proposal: GoatBotProposal,
    settled: GoatBotProposalStatus?,
    saving: Boolean,
    nowMillis: Long,
    onResolve: (Boolean) -> Unit,
) {
    val colors = GoatTheme.colors
    val effective = if (settled != null) proposal.copy(status = settled) else proposal
    // RN GoatBotProposalCard captures the clock once at mount; use the view model's injected clock.
    val mountedNow = remember(proposal.proposalId, proposal.status, proposal.expiresAtMillis, settled) {
        nowMillis
    }
    val open = effective.isOpen(mountedNow)
    GoatBotInsetCard {
        Text(
            text = effective.name,
            style = MaterialTheme.typography.titleMedium,
            color = colors.foreground,
        )
        val purpose = effective.purpose
        if (!purpose.isNullOrBlank()) {
            Text(
                text = purpose,
                style = MaterialTheme.typography.bodyMedium,
                color = colors.foreground,
            )
        }
        Text(
            text = effective.why,
            style = MaterialTheme.typography.bodyMedium,
            color = colors.foreground,
        )
        val instructions = effective.instructions
        if (!instructions.isNullOrBlank()) {
            Text(
                text = GoatBotProposalCopy.INSTRUCTIONS,
                style = MaterialTheme.typography.labelMedium,
                color = colors.foregroundMuted,
            )
            Text(
                text = instructions,
                style = MaterialTheme.typography.bodyMedium,
                color = colors.foreground,
            )
        }
        if (open) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                TextButton(
                    onClick = { onResolve(true) },
                    enabled = !saving,
                    modifier = Modifier
                        .weight(1f)
                        .heightIn(min = GoatTokens.MinTouchTarget),
                    colors = ButtonDefaults.textButtonColors(
                        contentColor = colors.foreground,
                        disabledContentColor = colors.foregroundMuted,
                    ),
                ) {
                    Text(GoatBotProposalCopy.ACCEPT, style = MaterialTheme.typography.labelLarge)
                }
                TextButton(
                    onClick = { onResolve(false) },
                    enabled = !saving,
                    modifier = Modifier
                        .weight(1f)
                        .heightIn(min = GoatTokens.MinTouchTarget),
                    colors = ButtonDefaults.textButtonColors(
                        contentColor = colors.foreground,
                        disabledContentColor = colors.foregroundMuted,
                    ),
                ) {
                    Text(GoatBotProposalCopy.DISMISS, style = MaterialTheme.typography.labelLarge)
                }
            }
        } else {
            Text(
                text = effective.closedLabel(mountedNow),
                style = MaterialTheme.typography.bodyMedium,
                color = colors.foregroundMuted,
            )
        }
    }
}

@Composable
private fun GoatBotInsetCard(
    modifier: Modifier = Modifier,
    content: @Composable ColumnScope.() -> Unit,
) {
    val colors = GoatTheme.colors
    Surface(
        modifier = modifier
            .fillMaxWidth()
            .padding(top = 8.dp),
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.groupedCard,
        contentColor = colors.foreground,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        tonalElevation = 0.dp,
        shadowElevation = 0.dp,
    ) {
        Column(
            modifier = Modifier.padding(horizontal = 16.dp, vertical = 12.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
            content = content,
        )
    }
}
