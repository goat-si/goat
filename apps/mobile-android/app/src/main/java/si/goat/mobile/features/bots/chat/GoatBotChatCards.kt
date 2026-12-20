package si.goat.mobile.features.bots.chat

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

@Composable
internal fun GoatBotQuestionCard(
    entry: GoatBotEntry.Bot,
    canAnswer: Boolean,
    onAnswer: (Int) -> Unit,
) {
    val colors = GoatTheme.colors
    val answerIndex = entry.answerIndex
    val picked = answerIndex?.let { index -> entry.options.getOrNull(index) }
    val open = picked == null
    GoatBotInsetCard(
        modifier = if (open) {
            Modifier.semantics { contentDescription = GoatBotQuestionCopy.CHOICES }
        } else {
            Modifier
        },
    ) {
        if (answerIndex != null && picked != null) {
            Text(
                text = GoatBotQuestionCopy.answeredLabel(answerIndex, picked, sending = false),
                style = MaterialTheme.typography.bodyLarge,
                color = colors.foreground,
            )
        } else {
            entry.options.forEachIndexed { index, option ->
                TextButton(
                    onClick = { onAnswer(index) },
                    enabled = canAnswer,
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = GoatTokens.MinTouchTarget),
                    colors = ButtonDefaults.textButtonColors(
                        contentColor = colors.foreground,
                        disabledContentColor = colors.foregroundMuted,
                    ),
                ) {
                    Text(
                        text = GoatBotQuestionCopy.choiceLabel(index, option),
                        style = MaterialTheme.typography.bodyLarge,
                        modifier = Modifier.fillMaxWidth(),
                        textAlign = TextAlign.Start,
                    )
                }
            }
            Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(
                    text = GoatBotQuestionCopy.SOMETHING_ELSE,
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foreground,
                )
                Text(
                    text = GoatBotQuestionCopy.SOMETHING_ELSE_HINT,
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                )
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
