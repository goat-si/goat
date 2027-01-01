package si.goat.mobile.features.prs.list

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.CallMerge
import androidx.compose.material.icons.rounded.Block
import androidx.compose.material.icons.rounded.Cancel
import androidx.compose.material.icons.rounded.CheckCircle
import androidx.compose.material.icons.rounded.Edit
import androidx.compose.material.icons.rounded.Layers
import androidx.compose.material.icons.rounded.Person
import androidx.compose.material.icons.rounded.Schedule
import androidx.compose.material.icons.rounded.Verified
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
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.features.prs.data.ChangeRequestTerminology
import si.goat.mobile.features.prs.data.PullRequestChecksState
import si.goat.mobile.features.prs.data.PullRequestLabel
import si.goat.mobile.features.prs.data.PullRequestStateTone
import si.goat.mobile.features.prs.data.PullRequestStatus
import si.goat.mobile.features.prs.data.PullRequestTime
import si.goat.mobile.features.prs.data.StatusTone
import si.goat.mobile.features.prs.data.capitalizeTerm
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.l10n.appCopy

/**
 * Port of `apps/mobile/src/features/pull-requests/PullRequestListRow.tsx:35-208`.
 *
 * Flat screen row with a hairline divider (or sidebar row when in split view), showing PR state
 * icon + optional conflict badge, author avatar, repository `#number`, optional stack count,
 * relative time, 2-line title, up to 2 tinted labels + `+N`, checks icon, review status icon,
 * and compact diff stats.
 *
 * Intentionally exposes NO watch star or watch toggle (audit row U5-18).
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
fun PullRequestListRow(
    item: EnvironmentPullRequestListEntry,
    selected: Boolean,
    sidebar: Boolean,
    busy: Boolean,
    quickActions: List<PullRequestRowQuickAction>,
    onSelect: (EnvironmentPullRequestListEntry) -> Unit,
    onAction: (EnvironmentPullRequestListEntry, String) -> Unit,
    modifier: Modifier = Modifier,
    nowMs: Long = System.currentTimeMillis(),
) {
    val tr = appCopy()
    val entry = item.entry
    val colors = GoatTheme.colors
    val status = PullRequestStatus.state(entry.state, entry.isDraft)
    val conflict = PullRequestStatus.conflict(entry.state, entry.isDraft, entry.mergeability, entry.baseBranch)
    val review = PullRequestListLogic.pullRequestListReviewStatus(entry)
    val checks = entry.checksState
    val terminology = ChangeRequestTerminology.forProvider(entry.provider)

    var menuExpanded by remember { mutableStateOf(false) }

    val rowBackground = when {
        selected -> colors.navSelectedIndicator
        sidebar -> colors.navSurface
        else -> colors.screen
    }
    val titleColor = colors.foreground
    val mutedColor = colors.foregroundMuted
    val tertiaryColor = colors.foregroundTertiary

    val spokenLabel = buildString {
        append(tr.phrase(terminology.singular.capitalizeTerm())).append(' ').append(entry.number)
        append(", ").append(entry.title)
        append(", ").append(tr.phrase(status.label))
        if (conflict != null) append(", ").append(tr(conflict))
        append(", ").append(entry.author?.login ?: tr("unknown author"))
        if (review != null) append(", ").append(tr(review.accessibleLabel))
        if (checks != null) append(", ").append(tr("Checks ${checks.wire}"))
        entry.stack?.let { append(", ").append(tr("Stack, ${it.position} of ${it.size}")) }
        if (entry.labels.isNotEmpty()) {
            append(", ").append(entry.labels.joinToString(", ") { it.name })
        }
        append(", ").append(tr(PullRequestListLogic.pullRequestListDiffStatsLabel(entry.additions, entry.deletions)))
    }

    Box(modifier = modifier.fillMaxWidth()) {
        val containerModifier = Modifier
            .fillMaxWidth()
            .then(
                if (sidebar) {
                    Modifier
                        .padding(horizontal = 8.dp, vertical = 2.dp)
                        .clip(RoundedCornerShape(12.dp))
                } else {
                    Modifier
                },
            )
            .background(rowBackground)
            .alpha(if (busy) 0.5f else 1f)
            .semantics(mergeDescendants = true) {
                contentDescription = spokenLabel
                this.selected = selected
            }
            .combinedClickable(
                enabled = !busy,
                role = Role.Button,
                onClickLabel = stringResource(R.string.action_open),
                onLongClickLabel = tr("Quick actions"),
                onClick = { onSelect(item) },
                onLongClick = { if (quickActions.isNotEmpty()) menuExpanded = true },
            )

        Row(
            modifier = containerModifier.padding(
                horizontal = if (sidebar) 12.dp else 16.dp,
                vertical = if (sidebar) 8.dp else 0.dp,
            ),
            horizontalArrangement = Arrangement.spacedBy(12.dp),
            verticalAlignment = Alignment.Top,
        ) {
            Box(
                modifier = Modifier.padding(top = if (sidebar) 2.dp else 12.dp),
                contentAlignment = Alignment.Center,
            ) {
                val (stateIcon, stateTint) = prStateIconAndTint(status.tone)
                Icon(
                    imageVector = stateIcon,
                    contentDescription = null,
                    tint = stateTint,
                    modifier = Modifier.size(20.dp),
                )
                if (conflict != null) {
                    PullRequestConflictBadge(
                        surfaceColor = rowBackground,
                        modifier = Modifier.align(Alignment.BottomEnd),
                    )
                }
            }

            Column(modifier = Modifier.weight(1f)) {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(vertical = if (sidebar) 0.dp else 10.dp),
                    verticalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    // Top metadata row: avatar + repo #number + stack + relative time
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        PullRequestAvatar(actor = entry.author, size = 18.dp)
                        Text(
                            text = buildAnnotatedString {
                                append(entry.repository)
                                append(' ')
                                withStyle(SpanStyle(color = tertiaryColor)) {
                                    append("#${entry.number}")
                                }
                            },
                            style = MaterialTheme.typography.bodySmall,
                            color = mutedColor,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f),
                        )
                        entry.stack?.let { stack ->
                            CompactInlineRow(spacing = 3.dp) {
                                Icon(
                                    imageVector = Icons.Rounded.Layers,
                                    contentDescription = null,
                                    tint = mutedColor,
                                    modifier = Modifier.size(13.dp),
                                )
                                Text(
                                    text = "${stack.position}/${stack.size}",
                                    style = GoatTokens.TabularNumericStyle,
                                    color = mutedColor,
                                    maxLines = 1,
                                )
                            }
                        }
                        Text(
                            text = PullRequestTime.relative(entry.updatedAt, nowMs),
                            style = GoatTokens.TabularNumericStyle,
                            color = tertiaryColor,
                            maxLines = 1,
                        )
                    }

                    // Title (2 lines max)
                    Text(
                        text = entry.title,
                        style = MaterialTheme.typography.titleMedium.copy(fontWeight = FontWeight.Medium),
                        color = titleColor,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                    )

                    // Bottom row: labels + checks + review + diff stats
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Row(
                            modifier = Modifier.weight(1f),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(4.dp),
                        ) {
                            entry.labels.take(2).forEach { label ->
                                PullRequestRowLabelPill(label = label, mutedColor = mutedColor)
                            }
                            if (entry.labels.size > 2) {
                                Text(
                                    text = "+${entry.labels.size - 2}",
                                    style = MaterialTheme.typography.labelMedium,
                                    color = tertiaryColor,
                                    maxLines = 1,
                                )
                            }
                        }
                        if (checks != null) {
                            val (checkIcon, checkTint) = checksIconAndTint(checks)
                            Icon(
                                imageVector = checkIcon,
                                contentDescription = tr("Checks ${checks.wire}"),
                                tint = checkTint,
                                modifier = Modifier.size(14.dp),
                            )
                        }
                        if (review != null) {
                            val (reviewIcon, reviewTint) = reviewIconAndTint(review)
                            Icon(
                                imageVector = reviewIcon,
                                contentDescription = tr(review.accessibleLabel),
                                tint = reviewTint,
                                modifier = Modifier.size(14.dp),
                            )
                        }
                        if (entry.additions > 0 || entry.deletions > 0) {
                            PullRequestDiffStats(
                                additions = entry.additions,
                                deletions = entry.deletions,
                                compact = true,
                            )
                        }
                    }
                }

                if (!sidebar) {
                    HorizontalDivider(
                        thickness = GoatTokens.BorderWidth,
                        color = colors.divider,
                    )
                }
            }
        }

        if (quickActions.isNotEmpty()) {
            PullRequestNestedMenu(
                expanded = menuExpanded,
                title = "#${entry.number} · ${entry.repository}",
                nodes = quickActions.map { action ->
                    PullRequestMenuNode(
                        id = action.id,
                        title = action.title,
                        destructive = action.destructive,
                    )
                },
                onDismiss = { menuExpanded = false },
                onSelect = { actionId -> onAction(item, actionId) },
            )
        }
    }
}

@Composable
private fun PullRequestRowLabelPill(
    label: PullRequestLabel,
    mutedColor: Color,
) {
    val labelColor = parseLabelHexColor(label.color)
    val badge = si.goat.mobile.features.prs.ui.pullRequestLabelBadgeColors(GoatTheme.colors, labelColor)
    Row(
        modifier = Modifier
            .widthIn(max = 152.dp)
            .clip(RoundedCornerShape(6.dp))
            .background(badge.background)
            .padding(horizontal = 6.dp, vertical = 2.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        if (badge.dot != null) {
            Box(
                modifier = Modifier
                    .size(6.dp)
                    .clip(CircleShape)
                    .background(badge.dot),
            )
        }
        Text(
            text = label.name,
            style = MaterialTheme.typography.labelMedium,
            color = badge.foreground,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

@Composable
private fun prStateIconAndTint(tone: PullRequestStateTone): Pair<ImageVector, Color> {
    val colors = GoatTheme.colors
    return when (tone) {
        PullRequestStateTone.OPEN -> Icons.AutoMirrored.Rounded.CallMerge to colors.prOpen
        PullRequestStateTone.MERGED -> Icons.AutoMirrored.Rounded.CallMerge to colors.prMerged
        PullRequestStateTone.CLOSED -> Icons.Rounded.Block to colors.prClosed
        PullRequestStateTone.DRAFT -> Icons.Rounded.Edit to colors.prDraft
    }
}

@Composable
private fun checksIconAndTint(state: PullRequestChecksState): Pair<ImageVector, Color> {
    val colors = GoatTheme.colors
    return when (state) {
        PullRequestChecksState.PASSING -> Icons.Rounded.CheckCircle to colors.statusOnline
        PullRequestChecksState.FAILING -> Icons.Rounded.Cancel to colors.danger
        PullRequestChecksState.PENDING -> Icons.Rounded.Schedule to colors.warning
    }
}

@Composable
private fun reviewIconAndTint(review: PullRequestListReviewStatus): Pair<ImageVector, Color> {
    val colors = GoatTheme.colors
    val tint = when (review.tone) {
        StatusTone.SUCCESS -> colors.statusOnline
        StatusTone.DANGER -> colors.danger
        StatusTone.WARNING -> colors.warning
        StatusTone.MUTED -> colors.foregroundMuted
    }
    val icon = when (review.kind) {
        PullRequestListReviewStatus.Kind.CHANGES_REQUESTED -> Icons.Rounded.Cancel
        PullRequestListReviewStatus.Kind.APPROVED -> Icons.Rounded.Verified
        PullRequestListReviewStatus.Kind.YOUR_REVIEW -> Icons.Rounded.Person
        PullRequestListReviewStatus.Kind.REVIEW_REQUIRED -> Icons.Rounded.Schedule
    }
    return icon to tint
}
