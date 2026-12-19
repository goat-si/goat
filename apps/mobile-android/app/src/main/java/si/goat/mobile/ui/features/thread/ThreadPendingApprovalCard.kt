package si.goat.mobile.ui.features.thread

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
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Shield
import androidx.compose.material.icons.rounded.KeyboardArrowLeft
import androidx.compose.material.icons.rounded.KeyboardArrowRight
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.core.ApprovalPresentation
import si.goat.mobile.core.PendingApproval
import si.goat.mobile.core.ProviderApprovalDecision
import si.goat.mobile.core.RequestResponseCapability
import si.goat.mobile.ui.components.GoatSurface
import si.goat.mobile.ui.components.GoatPill
import si.goat.mobile.ui.theme.GoatTheme

internal val PendingCardRadius = 20.dp
internal val PendingTitleStyle = TextStyle(fontSize = 18.sp, fontWeight = FontWeight.Bold, lineHeight = 24.sp)
internal val PendingBadgeStyle = TextStyle(fontSize = 12.sp, fontWeight = FontWeight.Medium)
internal val PendingBodyStyle = TextStyle(fontSize = 14.sp, lineHeight = 20.sp)
internal val PendingNoteStyle = TextStyle(fontSize = 12.sp, lineHeight = 17.sp)

/**
 * Quiet "1 / N" pager above a pending card; hidden for a single request (RN `PendingRequestPagerBar.tsx`).
 * Labels: "Pending approvals" / "Pending questions" (RN `ThreadDetailScreen.tsx:1800-1820`).
 */
@Composable
internal fun ThreadPendingRequestPager(index: Int, count: Int, label: String, onPrev: () -> Unit, onNext: () -> Unit) {
    if (count <= 1) return
    val colors = GoatTheme.colors
    val position = (index + 1).coerceIn(1, count)
    GoatPill(
        modifier = Modifier.fillMaxWidth(),
        shape = RoundedCornerShape(16.dp),
        containerColor = colors.card,
        verticalPadding = 2.dp,
    ) {
        Text(label, style = PendingBadgeStyle, color = colors.foregroundMuted, modifier = Modifier.weight(1f))
        PagerArrow(Icons.Rounded.KeyboardArrowLeft, "Previous request", enabled = position > 1, onClick = onPrev)
        Text(
            "$position / $count",
            style = PendingBadgeStyle.copy(fontWeight = FontWeight.SemiBold),
            color = colors.foreground,
            modifier = Modifier.sizeIn(minWidth = 44.dp).padding(horizontal = 4.dp),
        )
        PagerArrow(Icons.Rounded.KeyboardArrowRight, "Next request", enabled = position < count, onClick = onNext)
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
) {
    val colors = GoatTheme.colors
    val canRespond = approval.responseCapability == RequestResponseCapability.LIVE
    val disabled = !canRespond || responding || closed || !canOperateThread
    val warning = presentation.options.firstNotNullOfOrNull { it.warning }
    GoatSurface(shape = RoundedCornerShape(PendingCardRadius), modifier = Modifier.fillMaxWidth()) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    Icon(Icons.Outlined.Shield, null, tint = colors.warning, modifier = Modifier.size(13.dp))
                    Text(presentation.badge, style = PendingBadgeStyle, color = colors.warning, modifier = Modifier.semantics { heading() })
                }
                Text(presentation.title, style = PendingTitleStyle, color = colors.foreground)
            }
            Column(
                modifier = Modifier.heightIn(max = 200.dp).verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                approval.detail?.takeIf { it.isNotBlank() }?.let { detail ->
                    SelectionContainer { Text(detail, style = PendingBodyStyle, color = colors.foregroundMuted) }
                }
                approval.reason?.takeIf { it.isNotBlank() }?.let { Text(it, style = PendingNoteStyle, color = colors.warning) }
                if (!canRespond) {
                    Text(
                        "The provider process for this request is no longer available. Interrupt or restart the run to continue.",
                        style = PendingBodyStyle,
                        color = colors.foregroundMuted,
                    )
                }
                warning?.let { Text(it, style = PendingNoteStyle, color = colors.warning) }
            }
            if (closed) {
                Column(
                    verticalArrangement = Arrangement.spacedBy(4.dp),
                    modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                ) {
                    Text("This request is no longer open", style = PendingBodyStyle.copy(fontWeight = FontWeight.Medium), color = colors.foreground)
                    Text(
                        "Another device may have answered it, or the agent closed it. Nothing more to do here.",
                        style = PendingNoteStyle,
                        color = colors.foregroundMuted,
                    )
                }
            } else {
                FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    presentation.options.forEach { option ->
                        PendingActionButton(
                            label = option.label,
                            primary = option.decision == ProviderApprovalDecision.ACCEPT,
                            enabled = !disabled,
                            onClick = { onRespond(option.decision) },
                        )
                    }
                }
                if (responding) {
                    Text(
                        "Waiting for thread update…",
                        style = PendingNoteStyle,
                        color = colors.foregroundMuted,
                        modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                    )
                }
                if (!canOperateThread) {
                    Text("This connection cannot respond to approvals.", style = PendingNoteStyle, color = colors.foregroundMuted)
                }
            }
        }
    }
}

/** RN `Button` compact: primary is the ink fill, secondary the tonal surface. */
@Composable
internal fun PendingActionButton(
    label: String,
    primary: Boolean,
    enabled: Boolean,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val shape = RoundedCornerShape(16.dp)
    if (primary) {
        Button(
            onClick = onClick,
            enabled = enabled,
            shape = shape,
            colors = ButtonDefaults.buttonColors(containerColor = colors.primary, contentColor = colors.onPrimary),
            modifier = modifier.heightIn(min = 44.dp),
        ) { Text(label, style = PendingBodyStyle.copy(fontWeight = FontWeight.SemiBold)) }
    } else {
        OutlinedButton(
            onClick = onClick,
            enabled = enabled,
            shape = shape,
            border = BorderStroke(1.dp, colors.border),
            colors = ButtonDefaults.outlinedButtonColors(containerColor = colors.groupedCard, contentColor = colors.foreground),
            modifier = modifier.heightIn(min = 44.dp),
        ) { Text(label, style = PendingBodyStyle.copy(fontWeight = FontWeight.SemiBold)) }
    }
}
