package si.goat.mobile.features.bots.chat

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.border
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
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.designsystem.l10n.botApprovalCopy
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.inbox.HumanApprovalCardSection
import si.goat.mobile.features.settings.agentapprovals.AgentApprovalsCore
import si.goat.mobile.features.settings.agentapprovals.UnverifiedAgentReasonBox
import si.goat.mobile.features.settings.agentapprovals.rememberAgentApprovalsStrings
import si.goat.mobile.features.richcontent.LocalRichContentScope
import si.goat.mobile.features.threads.ThreadRequestCalls
import si.goat.mobile.features.threads.detail.CutApprovalNote
import si.goat.mobile.features.threads.detail.CutArgumentsNote
import si.goat.mobile.features.threads.detail.ThreadCodeCellApprovalDetails

@Composable
internal fun GoatBotApprovalCard(
    entry: GoatBotEntry.Approval,
    respondingApprovalId: String?,
    closed: Boolean,
    onRespond: (String) -> Unit,
    /** The thread of this chat, where the whole text of a request is read. */
    threadId: String? = null,
) {
    val colors = GoatTheme.colors
    // The presentation keeps canonical English; only its own whole phrases are translated, never an app's name.
    val copy = botApprovalCopy()
    val request = entry.request
    val presentation = request.presentation
    val responding = respondingApprovalId == request.requestId
    GoatBotInsetCard {
        Text(
            text = copy.phrase(presentation.badge),
            style = MaterialTheme.typography.labelMedium,
            color = colors.foregroundMuted,
        )
        Text(
            text = copy.phrase(presentation.title),
            style = MaterialTheme.typography.titleMedium,
            color = colors.foreground,
        )
        if (request.humanApproval != null) {
            HumanApprovalCardSection(request.humanApproval)
            if (request.humanApproval.actionSummary.isBlank()) {
                val fallbackDetail = request.detail.takeIf { it.isNotBlank() }?.let(AgentApprovalsCore::sanitizeUnverifiedReason)
                if (fallbackDetail != null) {
                    UnverifiedAgentReasonBox(fallbackDetail, rememberAgentApprovalsStrings().unverified)
                }
            }
        } else {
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
        }
        request.codeCell?.let { ThreadCodeCellApprovalDetails(it) }
        if (closed) {
            Text(
                text = copy.phrase(GoatBotApprovalCopy.CLOSED_TITLE),
                style = MaterialTheme.typography.titleMedium,
                color = colors.foreground,
            )
            Text(
                text = copy.phrase(GoatBotApprovalCopy.CLOSED_DETAIL),
                style = MaterialTheme.typography.bodyMedium,
                color = colors.foregroundMuted,
            )
        } else {
            if (responding) {
                Text(
                    text = copy.phrase(GoatBotApprovalCopy.RESPONDING),
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                )
            }
            if (request.codeCell?.isArgumentsCut == true) CutArgumentsNote()
            if (request.isTextCut) {
                val host = LocalRichContentScope.current?.host as? ThreadRequestCalls
                CutApprovalNote(
                    request.requestId,
                    if (host == null || threadId == null || !request.canLoadWhole) null else ({ host.loadWholeApproval(threadId, request.requestId) == CoreActionResult.Accepted }),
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
                        text = copy.phrase(option.label),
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
    val copy = botApprovalCopy()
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
                text = copy.phrase(GoatBotProposalCopy.INSTRUCTIONS),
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
                    Text(copy.phrase(GoatBotProposalCopy.ACCEPT), style = MaterialTheme.typography.labelLarge)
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
                    Text(copy.phrase(GoatBotProposalCopy.DISMISS), style = MaterialTheme.typography.labelLarge)
                }
            }
        } else {
            Text(
                text = copy.phrase(effective.closedLabel(mountedNow)),
                style = MaterialTheme.typography.bodyMedium,
                color = colors.foregroundMuted,
            )
        }
    }
}

@Composable
internal fun GoatBotInsetCard(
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
