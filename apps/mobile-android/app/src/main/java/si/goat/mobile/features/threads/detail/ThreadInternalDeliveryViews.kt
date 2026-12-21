package si.goat.mobile.features.threads.detail

import androidx.compose.animation.animateContentSize
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Forum
import androidx.compose.material.icons.outlined.Info
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material.icons.outlined.WarningAmber
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.KeyboardArrowUp
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.threads.ComposerAttachment

private val DeliveryCardRadius = 18.dp

/**
 * Neutral collapsible card list for `<remote_reports>` frames (RN `RemoteReportCard.tsx` & iOS
 * Build 15 `ThreadRemoteReportsCardView`, `$dev-design` light/dark tokens).
 */
@Composable
internal fun ThreadRemoteReportsCard(
    parsed: ThreadRemoteReportsMessage,
    onCopy: (String) -> Unit,
    onOpenThreadLink: ((String) -> Unit)?,
    attachments: List<ComposerAttachment> = emptyList(),
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    Column(
        modifier = modifier
            .fillMaxWidth()
            .padding(vertical = 4.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        parsed.reports.forEach { report ->
            ThreadSingleRemoteReportCard(
                report = report,
                onCopy = onCopy,
                onOpenThreadLink = onOpenThreadLink,
            )
        }
        if (parsed.outside.isNotBlank()) {
            Text(
                text = parsed.outside,
                style = MaterialTheme.typography.bodyMedium,
                color = colors.foregroundMuted,
                modifier = Modifier.padding(horizontal = 4.dp),
            )
        }
        if (attachments.isNotEmpty()) {
            ThreadAttachmentStrip(attachments)
        }
    }
}

@Composable
private fun ThreadSingleRemoteReportCard(
    report: ThreadRemoteReport,
    onCopy: (String) -> Unit,
    onOpenThreadLink: ((String) -> Unit)?,
) {
    val colors = GoatTheme.colors
    var expanded by rememberSaveable(report.id) { mutableStateOf(false) }

    val title = when {
        !report.threadId.isNullOrBlank() -> ThreadRemoteReportsParser.shortThreadIdLabel(report.threadId)
        !report.machine.isNullOrBlank() -> report.machine
        else -> stringResource(R.string.thread_delivery_report)
    }
    val statusLabel = when (report.status) {
        ThreadRemoteReportStatus.COMPLETED -> stringResource(R.string.thread_remote_report_completed)
        ThreadRemoteReportStatus.PROGRESS -> stringResource(R.string.thread_remote_report_in_progress)
        ThreadRemoteReportStatus.NEEDS_INPUT -> stringResource(R.string.thread_remote_report_needs_input)
        ThreadRemoteReportStatus.FAILED -> stringResource(R.string.thread_remote_report_failed)
        ThreadRemoteReportStatus.UNKNOWN -> report.statusText.trim().ifEmpty {
            stringResource(R.string.thread_remote_report_fallback)
        }
    }
    val statusColor: Color = when (report.status) {
        ThreadRemoteReportStatus.COMPLETED -> colors.statusOnline
        ThreadRemoteReportStatus.PROGRESS -> colors.focus
        ThreadRemoteReportStatus.NEEDS_INPUT -> colors.warning
        ThreadRemoteReportStatus.FAILED -> colors.danger
        ThreadRemoteReportStatus.UNKNOWN -> colors.foregroundMuted
    }

    Surface(
        shape = RoundedCornerShape(DeliveryCardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        tonalElevation = 0.dp,
        shadowElevation = 0.dp,
        modifier = Modifier
            .fillMaxWidth()
            .animateContentSize(),
    ) {
        Column(modifier = Modifier.fillMaxWidth()) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .clickable(role = Role.Button) { expanded = !expanded }
                    .padding(horizontal = 14.dp, vertical = 10.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Row(
                        modifier = Modifier.weight(1f),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Box(
                            modifier = Modifier
                                .size(8.dp)
                                .clip(CircleShape)
                                .background(statusColor),
                        )
                        Text(
                            text = title,
                            style = MaterialTheme.typography.bodyMedium.copy(fontWeight = FontWeight.SemiBold),
                            color = colors.foreground,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f, fill = false),
                        )
                        if (!report.machine.isNullOrBlank() && report.machine != title) {
                            DeliveryCapsuleTag(text = report.machine, color = colors.foregroundMuted)
                        }
                        DeliveryCapsuleTag(text = statusLabel, color = statusColor)
                    }
                    Icon(
                        imageVector = if (expanded) Icons.Rounded.KeyboardArrowUp else Icons.Rounded.KeyboardArrowDown,
                        contentDescription = null,
                        tint = colors.foregroundMuted,
                        modifier = Modifier.size(16.dp),
                    )
                }
                if (!expanded && report.preview.isNotBlank()) {
                    Text(
                        text = report.preview,
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foregroundMuted,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }

            if (expanded) {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(start = 14.dp, end = 14.dp, bottom = 12.dp, top = 2.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    if (report.body.isNotBlank()) {
                        MarkdownMessageBody(
                            markdown = report.body,
                            onCopyCode = onCopy,
                            onOpenThreadLink = onOpenThreadLink,
                            inCardContainer = true,
                        )
                    }
                    if (report.observedByGoat) {
                        Text(
                            text = stringResource(R.string.thread_remote_report_observed_by_goat),
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.foregroundMuted,
                        )
                    }
                }
            }
        }
    }
}

/**
 * Neutral collapsible card for cross-thread, bot-routed, watchdog, runtime-note, and decision
 * delivery notices (RN `InternalSystemMessageRow.tsx` & iOS Build 15 `ThreadInternalDeliveryCardView`).
 */
@Composable
internal fun ThreadInternalDeliveryCard(
    id: String,
    presentation: ThreadInternalDeliveryPresentation,
    timestampLabel: String,
    attachments: List<ComposerAttachment>,
    onCopy: (String) -> Unit,
    onOpenThreadLink: ((String) -> Unit)?,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    var expanded by rememberSaveable(id) { mutableStateOf(false) }

    val icon = when (presentation.kind) {
        ThreadInternalDeliveryKind.CROSS_THREAD -> Icons.Outlined.Forum
        ThreadInternalDeliveryKind.WATCHDOG -> Icons.Outlined.WarningAmber
        ThreadInternalDeliveryKind.RUNTIME_NOTE -> Icons.Outlined.Refresh
        ThreadInternalDeliveryKind.REMOTE_REPORTS,
        ThreadInternalDeliveryKind.DECISION,
        ThreadInternalDeliveryKind.SYSTEM_NOTICE,
        -> Icons.Outlined.Info
    }
    val title = when (presentation.kind) {
        ThreadInternalDeliveryKind.CROSS_THREAD -> {
            val sender = presentation.senderLabel?.takeIf { it.isNotBlank() }
            if (sender != null) {
                stringResource(R.string.thread_delivery_sent_by, sender)
            } else {
                stringResource(R.string.thread_delivery_cross_thread)
            }
        }
        ThreadInternalDeliveryKind.WATCHDOG -> stringResource(R.string.thread_delivery_watchdog)
        ThreadInternalDeliveryKind.RUNTIME_NOTE -> stringResource(R.string.thread_delivery_runtime_note)
        ThreadInternalDeliveryKind.REMOTE_REPORTS -> stringResource(R.string.thread_delivery_report)
        ThreadInternalDeliveryKind.DECISION -> stringResource(R.string.thread_delivery_decision)
        ThreadInternalDeliveryKind.SYSTEM_NOTICE -> stringResource(R.string.thread_delivery_system)
    }
    val badge = presentation.watchdogCode?.replace('_', ' ')?.takeIf { it.isNotBlank() }

    Surface(
        shape = RoundedCornerShape(DeliveryCardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        tonalElevation = 0.dp,
        shadowElevation = 0.dp,
        modifier = modifier
            .fillMaxWidth()
            .padding(vertical = 4.dp)
            .animateContentSize(),
    ) {
        Column(modifier = Modifier.fillMaxWidth()) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .clickable(role = Role.Button) { expanded = !expanded }
                    .padding(horizontal = 14.dp, vertical = 10.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Row(
                        modifier = Modifier.weight(1f),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Icon(
                            imageVector = icon,
                            contentDescription = null,
                            tint = colors.foregroundMuted,
                            modifier = Modifier.size(15.dp),
                        )
                        Text(
                            text = title,
                            style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.SemiBold),
                            color = colors.foregroundMuted,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f, fill = false),
                        )
                        if (badge != null) {
                            DeliveryCapsuleTag(text = badge, color = colors.foregroundMuted)
                        }
                    }
                    if (timestampLabel.isNotBlank()) {
                        Text(
                            text = timestampLabel,
                            style = GoatTokens.TabularNumericStyle.copy(fontSize = 12.sp),
                            color = colors.foregroundMuted,
                            maxLines = 1,
                        )
                    }
                    Icon(
                        imageVector = if (expanded) Icons.Rounded.KeyboardArrowUp else Icons.Rounded.KeyboardArrowDown,
                        contentDescription = null,
                        tint = colors.foregroundMuted,
                        modifier = Modifier.size(16.dp),
                    )
                }
                if (!expanded && presentation.summary.isNotBlank()) {
                    Text(
                        text = presentation.summary,
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foregroundMuted,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }

            if (expanded) {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(start = 14.dp, end = 14.dp, bottom = 12.dp, top = 2.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    if (presentation.body.isNotBlank()) {
                        MarkdownMessageBody(
                            markdown = presentation.body,
                            onCopyCode = onCopy,
                            onOpenThreadLink = onOpenThreadLink,
                            inCardContainer = true,
                        )
                    }
                    if (attachments.isNotEmpty()) {
                        ThreadAttachmentStrip(attachments)
                    }
                }
            }
        }
    }
}

@Composable
private fun DeliveryCapsuleTag(text: String, color: Color) {
    val colors = GoatTheme.colors
    Box(
        modifier = Modifier
            .clip(CircleShape)
            .background(colors.groupedCard)
            .padding(horizontal = 7.dp, vertical = 2.dp),
    ) {
        Text(
            text = text,
            fontSize = 12.sp,
            lineHeight = 16.sp,
            fontWeight = FontWeight.Medium,
            color = color,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}
