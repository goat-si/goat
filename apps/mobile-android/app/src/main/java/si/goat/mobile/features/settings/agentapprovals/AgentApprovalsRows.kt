package si.goat.mobile.features.settings.agentapprovals

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.KeyboardArrowRight
import androidx.compose.material.icons.outlined.KeyboardArrowDown
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

@Composable
internal fun WaitingApprovalsBanner(
    count: Int,
    strings: AgentApprovalsStrings,
    onOpenInbox: (() -> Unit)?,
) {
    val colors = GoatTheme.colors
    ApprovalsSectionCard {
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Row(
                modifier = Modifier.weight(1f),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Box(
                    modifier = Modifier
                        .size(7.dp)
                        .background(colors.attention, CircleShape),
                )
                Text(
                    text = strings.waiting(count),
                    style = MaterialTheme.typography.titleSmall,
                    fontWeight = FontWeight.SemiBold,
                    color = colors.foreground,
                )
            }
            if (onOpenInbox != null) {
                ApprovalOutlineButton(
                    label = strings.openInbox,
                    enabled = true,
                    onClick = onOpenInbox,
                )
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun ScopedTaskLeaseRow(
    lease: ProjectedLease,
    actionStatus: ApprovalRowActionStatus?,
    strings: AgentApprovalsStrings,
    onRevoke: (() -> Unit)?,
) {
    val colors = GoatTheme.colors
    var detailsOpen by remember(lease.leaseId) { mutableStateOf(false) }
    val machines = lease.targetNodes.joinToString(", ")
    val pending = actionStatus == ApprovalRowActionStatus.PENDING

    Column(
        modifier = Modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.Top,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Column(
                modifier = Modifier.weight(1f),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                Text(
                    text = machines,
                    style = MaterialTheme.typography.titleSmall,
                    fontWeight = FontWeight.SemiBold,
                    color = colors.foreground,
                )
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                    verticalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    ApprovalStatusBadge(
                        label = strings.riskLabel(lease.riskClass),
                        tone = lease.riskTone,
                    )
                    Text(
                        text = strings.timeLeft(lease.compactTimeLeft),
                        style = MaterialTheme.typography.bodySmall.copy(fontFeatureSettings = "tnum"),
                        color = colors.foregroundMuted,
                    )
                }
            }
            if (lease.canRevoke && onRevoke != null) {
                ApprovalOutlineButton(
                    label = if (pending) strings.revoking else strings.revoke,
                    enabled = !pending,
                    a11yLabel = if (pending) null else strings.revokeForA11y(machines),
                    onClick = onRevoke,
                )
            }
        }
        if (actionStatus == ApprovalRowActionStatus.FAILED) {
            Text(
                text = strings.revokeFailed,
                style = MaterialTheme.typography.bodySmall,
                color = colors.danger,
                modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
            )
        }
        SignedFactsBlock(lease.signedDisplayFields)
        UnverifiedAgentReasonBox(lease.unverifiedAgentReason, strings.unverified)
        Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(4.dp),
                modifier = Modifier
                    .defaultMinSize(minHeight = GoatTokens.MinTouchTarget)
                    .clickable { detailsOpen = !detailsOpen }
                    .padding(vertical = 4.dp),
            ) {
                Icon(
                    imageVector = if (detailsOpen) Icons.Outlined.KeyboardArrowDown else Icons.AutoMirrored.Outlined.KeyboardArrowRight,
                    contentDescription = null,
                    tint = colors.foregroundMuted,
                    modifier = Modifier.size(16.dp),
                )
                Text(
                    text = strings.details,
                    style = MaterialTheme.typography.labelMedium,
                    color = colors.foregroundMuted,
                )
            }
            if (detailsOpen) {
                Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    Text(
                        text = "${strings.leaseId}: ${lease.leaseId}",
                        style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                        color = colors.foregroundMuted,
                    )
                    Text(
                        text = "${strings.planHash}: ${lease.planHash}",
                        style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                        color = colors.foregroundMuted,
                    )
                }
            }
        }
    }
}

@Composable
internal fun StandingPermissionRow(
    grant: StandingPermissionView,
    actionStatus: ApprovalRowActionStatus?,
    strings: AgentApprovalsStrings,
    onRevoke: (() -> Unit)?,
) {
    val colors = GoatTheme.colors
    val pending = actionStatus == ApprovalRowActionStatus.PENDING
    val allowed = if (grant.target != null) "${grant.action} → ${grant.target}" else grant.action
    val metaParts = buildList {
        if (grant.account.isNotBlank()) add(grant.account)
        grant.bot?.let { add(strings.onlyBot(it)) }
        grant.createdAtMs?.let { add(strings.since(it)) }
    }
    val a11yTarget = listOfNotNull(grant.app, allowed, grant.bot).filter { it.isNotBlank() }.joinToString(", ")

    Column(
        modifier = Modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.Top,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Column(
                modifier = Modifier.weight(1f),
                verticalArrangement = Arrangement.spacedBy(3.dp),
            ) {
                Text(
                    text = grant.app,
                    style = MaterialTheme.typography.titleSmall,
                    fontWeight = FontWeight.SemiBold,
                    color = colors.foreground,
                )
                Text(
                    text = allowed,
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foreground,
                )
                if (metaParts.isNotEmpty()) {
                    Text(
                        text = metaParts.joinToString(" · "),
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                    )
                }
            }
            if (grant.canRevoke && onRevoke != null) {
                ApprovalOutlineButton(
                    label = if (pending) strings.revoking else strings.revoke,
                    enabled = !pending,
                    a11yLabel = if (pending) null else strings.revokeForA11y(a11yTarget),
                    onClick = onRevoke,
                )
            }
        }
        if (actionStatus == ApprovalRowActionStatus.FAILED) {
            Text(
                text = strings.revokeFailed,
                style = MaterialTheme.typography.bodySmall,
                color = colors.danger,
                modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
            )
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun ApprovalReceiptRow(
    receipt: ProjectedReceipt,
    actionStatus: ApprovalRowActionStatus?,
    strings: AgentApprovalsStrings,
    onUndo: (() -> Unit)?,
) {
    val colors = GoatTheme.colors
    val pending = actionStatus == ApprovalRowActionStatus.PENDING
    val badgeTone = if (receipt.undo == ApprovalReceiptUndoState.UNDONE) "muted" else receipt.statusTone

    Column(
        modifier = Modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.Top,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Column(
                modifier = Modifier.weight(1f),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                Text(
                    text = receipt.targetNode,
                    style = MaterialTheme.typography.titleSmall,
                    fontWeight = FontWeight.SemiBold,
                    color = colors.foreground,
                )
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                    verticalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    ApprovalStatusBadge(
                        label = strings.statusLabel(receipt.status, receipt.undo),
                        tone = badgeTone,
                    )
                    Text(
                        text = strings.decidedAt(receipt.decidedAtMs),
                        style = MaterialTheme.typography.bodySmall.copy(fontFeatureSettings = "tnum"),
                        color = colors.foregroundMuted,
                    )
                }
            }
            if (receipt.canUndo && onUndo != null) {
                ApprovalOutlineButton(
                    label = if (pending) strings.undoing else strings.undo,
                    enabled = !pending,
                    a11yLabel = if (pending) null else strings.undoForA11y(receipt.targetNode),
                    onClick = onUndo,
                )
            }
        }
        if (actionStatus == ApprovalRowActionStatus.FAILED) {
            Text(
                text = strings.undoFailed(receipt.targetNode),
                style = MaterialTheme.typography.bodySmall,
                color = colors.danger,
                modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
            )
        }
        if (receipt.status == ApprovalReceiptStatus.UNKNOWN_OUTCOME) {
            Text(
                text = strings.unknownHint(receipt.targetNode),
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
            )
        }
        SignedFactsBlock(receipt.signedDisplayFields)
        UnverifiedAgentReasonBox(receipt.unverifiedAgentReason, strings.unverified)
    }
}
