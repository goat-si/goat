package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Shield
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowLeft
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatSelectionContainer
import si.goat.mobile.designsystem.components.endCaptureOnRemoval
import si.goat.mobile.designsystem.l10n.appCopy
import si.goat.mobile.features.threads.ApprovalPresentation
import si.goat.mobile.features.threads.PendingApproval
import si.goat.mobile.features.threads.ProviderApprovalDecision
import si.goat.mobile.features.threads.RequestResponseCapability
import si.goat.mobile.designsystem.components.GoatCard
import si.goat.mobile.designsystem.components.GoatPillButton
import si.goat.mobile.designsystem.components.GoatPrimaryButton
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.readerTextStyle

internal val PendingCardRadius = 20.dp

private val PendingTitleBase = TextStyle(fontSize = 18.sp, fontWeight = FontWeight.Bold, lineHeight = 24.sp)
private val PendingBadgeBase = TextStyle(fontSize = 12.sp, fontWeight = FontWeight.Medium)
private val PendingBodyBase = TextStyle(fontSize = 14.sp, lineHeight = 20.sp)
private val PendingNoteBase = TextStyle(fontSize = 12.sp, lineHeight = 17.sp)

// The request cards at the reader's text size (Settings > Appearance).
internal val PendingTitleStyle: TextStyle get() = readerTextStyle(PendingTitleBase)
internal val PendingBadgeStyle: TextStyle get() = readerTextStyle(PendingBadgeBase)
internal val PendingBodyStyle: TextStyle get() = readerTextStyle(PendingBodyBase)
internal val PendingNoteStyle: TextStyle get() = readerTextStyle(PendingNoteBase)

/**
 * Quiet "1 / N" pager above a pending card; hidden for a single request (RN `PendingRequestPagerBar.tsx`).
 * Labels: "Pending approvals" / "Pending questions" (RN `ThreadDetailScreen.tsx:1800-1820`).
 */
@Composable
internal fun ThreadPendingRequestPager(index: Int, count: Int, label: String, onPrev: () -> Unit, onNext: () -> Unit) {
    if (count <= 1) return
    val colors = GoatTheme.colors
    val position = (index + 1).coerceIn(1, count)
    GoatCard(
        modifier = Modifier.fillMaxWidth(),
        radius = 16.dp,
        contentPadding = androidx.compose.foundation.layout.PaddingValues(horizontal = 12.dp, vertical = 2.dp),
    ) {
      Row(verticalAlignment = Alignment.CenterVertically) {
        Text(label, style = PendingBadgeStyle, color = colors.foregroundMuted, modifier = Modifier.weight(1f))
        PagerArrow(Icons.AutoMirrored.Rounded.KeyboardArrowLeft, stringResource(R.string.b33_request_previous), enabled = position > 1, onClick = onPrev)
        Text(
            "$position / $count",
            style = PendingBadgeStyle.copy(fontWeight = FontWeight.SemiBold),
            color = colors.foreground,
            modifier = Modifier.sizeIn(minWidth = 44.dp).padding(horizontal = 4.dp),
        )
        PagerArrow(Icons.AutoMirrored.Rounded.KeyboardArrowRight, stringResource(R.string.b33_request_next), enabled = position < count, onClick = onNext)
      }
    }
}

@Composable
private fun PagerArrow(
    icon: androidx.compose.ui.graphics.vector.ImageVector,
    label: String,
    enabled: Boolean,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    androidx.compose.foundation.layout.Box(
        modifier = Modifier
            .size(36.dp)
            .workLogPressable(onTap = if (enabled) onClick else null, onLongPress = null)
            .semantics { contentDescription = label },
        contentAlignment = Alignment.Center,
    ) {
        Icon(icon, null, tint = if (enabled) colors.foreground else colors.foregroundTertiary)
    }
}

/**
 * The pending approval above the composer (RN `PendingApprovalCard.tsx:150-330`): warning badge, title, the request
 * text, reason and option warning, then the request's buttons (accept primary, the rest secondary). A request the
 * machine says is no longer open turns into a notice without buttons; "Waiting for thread update…" while responding.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun ThreadPendingApprovalCard(
    approval: PendingApproval,
    presentation: ApprovalPresentation,
    canOperateThread: Boolean,
    responding: Boolean,
    closed: Boolean,
    onRespond: (ProviderApprovalDecision) -> Unit,
    compact: Boolean = false,
    /** The request is a saved one, and whether it is still open is being asked. */
    isChecking: Boolean = false,
    /** Reads the whole text of a request that came without its item. */
    onLoadWhole: (suspend () -> Boolean)? = null,
) {
    val colors = GoatTheme.colors
    val canRespond = approval.responseCapability == RequestResponseCapability.LIVE
    val disabled = !canRespond || responding || closed || !canOperateThread || isChecking
    val warning = presentation.options.firstNotNullOfOrNull { it.warning }
    val tr = appCopy()
    GoatCard(radius = PendingCardRadius, modifier = Modifier.fillMaxWidth()) {
        Column(verticalArrangement = Arrangement.spacedBy(if (compact) 8.dp else 12.dp)) {
            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    Icon(Icons.Outlined.Shield, null, tint = colors.warning, modifier = Modifier.size(13.dp))
                    Text(approvalBadge(presentation.badge), style = PendingBadgeStyle, color = colors.warning, modifier = Modifier.semantics { heading() })
                }
                // The name of an app stays as it is, whatever word it is.
                Text(if (approval.computerUseApp != null) presentation.title else approvalTitle(presentation.title), style = PendingTitleStyle, color = colors.foreground)
            }
            Column(
                modifier = Modifier.heightIn(max = if (compact) 100.dp else 200.dp)
                    .endCaptureOnRemoval(approval.requestId).verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(if (compact) 6.dp else 8.dp),
            ) {
                approval.detail?.takeIf { it.isNotBlank() }?.let { detail ->
                    GoatSelectionContainer { Text(detail, style = PendingBodyStyle, color = colors.foregroundMuted) }
                }
                approval.codeCell?.let { ThreadCodeCellApprovalDetails(it) }
                approval.reason?.takeIf { it.isNotBlank() }?.let { Text(it, style = PendingNoteStyle, color = colors.warning) }
                if (!canRespond) {
                    Text(
                        stringResource(R.string.b23t_input_process_gone),
                        style = PendingBodyStyle,
                        color = colors.foregroundMuted,
                    )
                }
                warning?.let { Text(it, style = PendingNoteStyle, color = colors.warning) }
            }
            if (approval.codeCell?.isArgumentsCut == true && !closed) CutArgumentsNote()
            if (approval.isTextCut && !closed) CutApprovalNote(approval.requestId, onLoadWhole.takeIf { approval.canLoadWhole })
            if (closed) {
                Column(
                    verticalArrangement = Arrangement.spacedBy(4.dp),
                    modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                ) {
                    Text(stringResource(R.string.b33_request_closed), style = PendingBodyStyle.copy(fontWeight = FontWeight.Medium), color = colors.foreground)
                    Text(
                        stringResource(R.string.b33_request_closed_detail),
                        style = PendingNoteStyle,
                        color = colors.foregroundMuted,
                    )
                }
            } else {
                FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    presentation.options.forEach { option ->
                        val canonicalLabel = if (option.label == "Allow always") "Always allow" else option.label
                        PendingActionButton(
                            label = tr.phrase(canonicalLabel),
                            primary = option.decision == ProviderApprovalDecision.ACCEPT,
                            enabled = !disabled,
                            onClick = { onRespond(option.decision) },
                        )
                    }
                }
                if (responding) {
                    Text(
                        stringResource(R.string.inbox_queue_waiting_update),
                        style = PendingNoteStyle,
                        color = colors.foregroundMuted,
                        modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                    )
                }
                if (!canOperateThread) {
                    Text(stringResource(R.string.inbox_queue_cannot_approve), style = PendingNoteStyle, color = colors.foregroundMuted)
                }
            }
        }
    }
}

/** RN `Button` compact: the accept decision is the primary button, the rest pill buttons (A4 look rows 22-23). */
@Composable
internal fun PendingActionButton(
    label: String,
    primary: Boolean,
    enabled: Boolean,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    fullWidth: Boolean = false,
    maxLines: Int = 1,
) {
    if (primary) {
        GoatPrimaryButton(text = label, onClick = onClick, modifier = modifier, enabled = enabled, fullWidth = fullWidth, maxLines = maxLines)
    } else {
        GoatPillButton(text = label, onClick = onClick, modifier = modifier, enabled = enabled, fullWidth = fullWidth, maxLines = maxLines)
    }
}

/** The words of ThreadApprovalPresentation.kt in the phone's language. */
@Composable
private fun approvalBadge(badge: String): String =
    if (badge == "Sign-in required") stringResource(R.string.b33_sign_in_required) else appCopy().phrase(badge)

@Composable
private fun approvalTitle(title: String): String =
    if (title == "Permission required") stringResource(R.string.b23_bot_permission_required) else appCopy().phrase(title)
