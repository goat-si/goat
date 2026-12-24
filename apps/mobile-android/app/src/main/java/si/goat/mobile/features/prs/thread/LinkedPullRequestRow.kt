package si.goat.mobile.features.prs.thread

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.CallMerge
import androidx.compose.material.icons.rounded.Cancel
import androidx.compose.material.icons.rounded.CheckCircle
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.EditNote
import androidx.compose.material.icons.rounded.Layers
import androidx.compose.material.icons.rounded.Schedule
import androidx.compose.material.icons.rounded.Visibility
import androidx.compose.material.icons.rounded.Warning
import androidx.compose.material3.HorizontalDivider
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
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import java.text.NumberFormat
import java.util.Locale
import si.goat.mobile.features.prs.data.ChangeRequestTerminology
import si.goat.mobile.features.prs.data.PullRequestReviewDecision
import si.goat.mobile.features.prs.data.PullRequestState
import si.goat.mobile.features.prs.data.PullRequestStateTone
import si.goat.mobile.features.prs.data.PullRequestStatus
import si.goat.mobile.features.prs.data.PullRequestTime
import si.goat.mobile.features.prs.data.StatusGlyph
import si.goat.mobile.features.prs.data.StatusTone
import si.goat.mobile.features.prs.data.capitalizeTerm
import si.goat.mobile.features.prs.ui.PullRequestMenu
import si.goat.mobile.features.prs.ui.PullRequestMenuItem
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.l10n.appCopy

/**
 * Row composable for [ThreadPullRequestsSheet].
 * Ports apps/mobile/src/features/threads/LinkedPullRequestList.tsx:57-178.
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
internal fun LinkedPullRequestRow(
    line: ThreadPullRequestLine,
    separator: Boolean,
    canOpen: Boolean,
    menuItems: List<PullRequestMenuItem>,
    onOpen: () -> Unit,
    onSelectMenu: (PullRequestMenuItem) -> Unit,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    val link = line.link
    val snapshot = link.snapshot
    val status = snapshot?.let { PullRequestStatus.state(it.state, it.isDraft) }
    val conflict = snapshot?.let { PullRequestStatus.conflict(it.state, it.isDraft, it.mergeability, null) }
    val open = snapshot == null || snapshot.state == PullRequestState.OPEN
    val checks = if (open && snapshot?.checksState != null) PullRequestStatus.checksState(snapshot.checksState) else null
    val review = if (open) snapshot?.reviewDecision else null
    val watching = open && link.watching
    val additions = snapshot?.additions ?: 0
    val deletions = snapshot?.deletions ?: 0
    val formatter = remember { NumberFormat.getIntegerInstance(Locale.getDefault()) }
    val term = ChangeRequestTerminology.forProvider(link.provider)

    var menuExpanded by remember { mutableStateOf(false) }

    val spokenLabel = buildString {
        append("${term.singular.capitalizeTerm()} ${link.number}, ")
        append(snapshot?.title ?: tr("waiting for host state"))
        if (status != null) append(", ${status.label}")
        if (conflict != null) append(", ${conflict.lowercase()}")
        append(", ${link.repository}")
        if (line.stack != null) append(", stack of ${line.stack.size}")
        if (watching) append(", watching")
        if (checks != null) append(", checks ${snapshot?.checksState?.wire}")
        if (review != null) append(", ${reviewAccessibleLabel(review)}")
    }

    Box(Modifier.fillMaxWidth()) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .clip(RoundedCornerShape(12.dp))
                .combinedClickable(
                    role = Role.Button,
                    onClickLabel = if (canOpen) tr("Open ${term.singular}") else tr("Actions"),
                    onLongClickLabel = tr("Actions"),
                    onClick = { if (canOpen) onOpen() else if (menuItems.isNotEmpty()) menuExpanded = true },
                    onLongClick = { if (menuItems.isNotEmpty()) menuExpanded = true },
                )
                .padding(start = 16.dp + (minOf(line.depth, 3) * 16).dp, end = 16.dp)
                .semantics(mergeDescendants = true) { contentDescription = spokenLabel },
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            if (line.depth > 0) {
                Box(Modifier.width(1.dp).height(56.dp).background(colors.border))
            }
            Box(Modifier.padding(top = 10.dp)) {
                val (icon, tint) = stateIconAndTint(status?.tone)
                Icon(icon, contentDescription = null, tint = tint, modifier = Modifier.size(20.dp))
                if (conflict != null) {
                    Icon(
                        imageVector = Icons.Rounded.Warning,
                        contentDescription = null,
                        tint = colors.danger,
                        modifier = Modifier
                            .size(13.dp)
                            .align(Alignment.BottomEnd)
                            .offset(x = 3.dp, y = 3.dp),
                    )
                }
            }
            Column(Modifier.weight(1f)) {
                Column(
                    Modifier.fillMaxWidth().padding(vertical = 10.dp),
                    verticalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    Row(
                        Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Row(
                            Modifier.weight(1f),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                        ) {
                            snapshot?.author?.let { author ->
                                Box(
                                    Modifier.size(18.dp).clip(CircleShape).background(colors.groupedCard),
                                    contentAlignment = Alignment.Center,
                                ) {
                                    Text(
                                        text = author.login.firstOrNull()?.uppercase() ?: "?",
                                        style = MaterialTheme.typography.labelMedium,
                                        color = colors.foregroundMuted,
                                    )
                                }
                            }
                            Text(
                                text = link.repository,
                                style = MaterialTheme.typography.bodySmall,
                                color = colors.foregroundMuted,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                                modifier = Modifier.weight(1f, fill = false),
                            )
                            Text(
                                text = "#${link.number}",
                                style = MaterialTheme.typography.bodySmall,
                                color = colors.foregroundTertiary,
                                maxLines = 1,
                            )
                        }
                        if (line.stack != null) {
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(3.dp),
                            ) {
                                Icon(
                                    Icons.Rounded.Layers,
                                    contentDescription = null,
                                    tint = colors.foregroundMuted,
                                    modifier = Modifier.size(13.dp),
                                )
                                Text(
                                    text = line.stack.size.toString(),
                                    style = GoatTokens.TabularNumericStyle,
                                    color = colors.foregroundMuted,
                                )
                            }
                        }
                        if (watching) {
                            Icon(
                                Icons.Rounded.Visibility,
                                contentDescription = null,
                                tint = colors.foregroundMuted,
                                modifier = Modifier.size(14.dp),
                            )
                        }
                        if (checks != null) {
                            val (glyph, tone) = checks
                            Icon(
                                imageVector = checkGlyphIcon(glyph),
                                contentDescription = null,
                                tint = toneColor(tone),
                                modifier = Modifier.size(14.dp),
                            )
                        }
                        if (review != null) {
                            val (rIcon, rTint) = reviewDecisionIcon(review)
                            Icon(rIcon, contentDescription = null, tint = rTint, modifier = Modifier.size(14.dp))
                        }
                        if (additions > 0) {
                            Text(
                                text = "+${formatter.format(additions)}",
                                style = GoatTokens.TabularNumericStyle,
                                color = colors.diffAddForeground,
                                maxLines = 1,
                            )
                        }
                        if (deletions > 0) {
                            Text(
                                text = "\u2212${formatter.format(deletions)}",
                                style = GoatTokens.TabularNumericStyle,
                                color = colors.diffRemoveForeground,
                                maxLines = 1,
                            )
                        }
                        snapshot?.updatedAt?.let { updatedAt ->
                            Text(
                                text = PullRequestTime.relative(updatedAt),
                                style = GoatTokens.TabularNumericStyle,
                                color = colors.foregroundTertiary,
                                maxLines = 1,
                            )
                        }
                    }
                    Text(
                        text = snapshot?.title ?: tr("Waiting for host state"),
                        style = MaterialTheme.typography.bodyLarge.copy(fontWeight = FontWeight.Medium),
                        color = colors.foreground,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                if (separator) {
                    HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
                }
            }
        }
        PullRequestMenu(
            expanded = menuExpanded,
            items = menuItems,
            onDismiss = { menuExpanded = false },
            onSelect = { item ->
                menuExpanded = false
                onSelectMenu(item)
            },
        )
    }
}

@Composable
private fun stateIconAndTint(tone: PullRequestStateTone?) = when (tone) {
    PullRequestStateTone.OPEN -> Icons.Rounded.CallMerge to GoatTheme.colors.prOpen
    PullRequestStateTone.MERGED -> Icons.Rounded.CallMerge to GoatTheme.colors.prMerged
    PullRequestStateTone.CLOSED -> Icons.Rounded.Close to GoatTheme.colors.prClosed
    PullRequestStateTone.DRAFT -> Icons.Rounded.EditNote to GoatTheme.colors.prDraft
    null -> Icons.Rounded.CallMerge to GoatTheme.colors.foregroundMuted
}

@Composable
private fun checkGlyphIcon(glyph: StatusGlyph) = when (glyph) {
    StatusGlyph.PASSED -> Icons.Rounded.CheckCircle
    StatusGlyph.FAILED -> Icons.Rounded.Cancel
    StatusGlyph.PENDING -> Icons.Rounded.Schedule
    else -> Icons.Rounded.Schedule
}

@Composable
private fun toneColor(tone: StatusTone): Color = when (tone) {
    StatusTone.SUCCESS -> GoatTheme.colors.statusOnline
    StatusTone.DANGER -> GoatTheme.colors.danger
    StatusTone.WARNING -> GoatTheme.colors.warning
    StatusTone.MUTED -> GoatTheme.colors.foregroundMuted
}

@Composable
private fun reviewDecisionIcon(decision: PullRequestReviewDecision) = when (decision) {
    PullRequestReviewDecision.APPROVED -> Icons.Rounded.CheckCircle to GoatTheme.colors.statusOnline
    PullRequestReviewDecision.CHANGES_REQUESTED -> Icons.Rounded.Cancel to GoatTheme.colors.danger
    PullRequestReviewDecision.REVIEW_REQUIRED -> Icons.Rounded.Schedule to GoatTheme.colors.foregroundMuted
}

private fun reviewAccessibleLabel(decision: PullRequestReviewDecision): String = when (decision) {
    PullRequestReviewDecision.APPROVED -> "Reviews approved"
    PullRequestReviewDecision.CHANGES_REQUESTED -> "Changes requested"
    PullRequestReviewDecision.REVIEW_REQUIRED -> "Review required"
}
