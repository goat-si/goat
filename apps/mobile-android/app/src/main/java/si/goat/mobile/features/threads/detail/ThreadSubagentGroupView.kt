package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.outlined.Computer
import androidx.compose.material.icons.outlined.Group
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.KeyboardArrowUp
import androidx.compose.ui.res.stringResource
import si.goat.mobile.R
import si.goat.mobile.designsystem.l10n.describedAs
import si.goat.mobile.features.threads.ProviderNativeReadOnlyBadge
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import si.goat.mobile.designsystem.components.GoatGlyphRenderingMode
import si.goat.mobile.designsystem.components.GoatProviderGlyph
import si.goat.mobile.designsystem.theme.GoatColorTokens
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.threads.SubagentCallPayload
import si.goat.mobile.features.threads.SubagentRunStatus

private val SUBAGENT_AVATAR_SIZE = 28.dp
private val SUBAGENT_AVATAR_OVERLAP = (-7).dp
private val SUBAGENT_CARD_RADIUS = 12.dp

/**
 * Subagents group row & expanded card matching RN `ThreadSubagentGroup` + `SubagentRow`
 * (`thread-subagent-group.tsx:94-235`, `SubagentRow.tsx:73-247`).
 */
@Composable
internal fun ThreadSubagentGroupView(
    row: ThreadFeedPresentationRow.SubagentGroup,
    onToggleExpanded: () -> Unit,
    onOpenChildThread: ((String) -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    val agents = row.subagents
    if (agents.isEmpty()) return
    val grouped = agents.size > 1
    val label = "${agents.size} subagents"
    val summary = summarizeSubagentStatuses(agents.map { it.status })
    val elapsed = subagentGroupElapsedLabel(agents)
    val summaryInk = when {
        agents.any { it.status.isActive } -> colors.focus
        agents.any { it.status == SubagentRunStatus.FAILED } -> colors.danger
        else -> colors.foregroundMuted
    }

    Column(modifier = Modifier.fillMaxWidth()) {
        if (grouped) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = 56.dp)
                    .clip(RoundedCornerShape(8.dp))
                    .clickable(role = Role.Button, onClick = onToggleExpanded)
                    .padding(vertical = 8.dp)
                    .describedAs(state = stringResource(if (row.expanded) R.string.rich_details_expanded else R.string.rich_details_collapsed))
                    .semantics(mergeDescendants = true) {
                        contentDescription = "$label, $summary"
                    },
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                SubagentAvatarStack(agents = agents, colors = colors)
                Column(
                    modifier = Modifier.weight(1f),
                    verticalArrangement = Arrangement.spacedBy(2.dp),
                ) {
                    Text(
                        text = label,
                        style = MaterialTheme.typography.labelLarge,
                        color = colors.foreground,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    Text(
                        text = summary,
                        style = MaterialTheme.typography.bodySmall,
                        color = summaryInk,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                if (elapsed.isNotEmpty()) {
                    Text(
                        text = elapsed,
                        style = GoatTokens.TabularNumericStyle,
                        color = colors.foregroundMuted,
                        maxLines = 1,
                    )
                }
                Icon(
                    imageVector = if (row.expanded) Icons.Rounded.KeyboardArrowUp else Icons.Rounded.KeyboardArrowDown,
                    contentDescription = null,
                    tint = colors.foregroundMuted,
                    modifier = Modifier.size(18.dp),
                )
            }
        }

        if (!grouped || row.expanded) {
            Surface(
                shape = RoundedCornerShape(SUBAGENT_CARD_RADIUS),
                color = colors.card.copy(alpha = 0.5f),
                border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(bottom = 4.dp),
            ) {
                Column(
                    modifier = Modifier.padding(4.dp),
                    verticalArrangement = Arrangement.spacedBy(1.dp),
                ) {
                    agents.forEachIndexed { idx, agent ->
                        SubagentMemberRow(agent = agent, onOpenChildThread = onOpenChildThread)
                        if (idx < agents.lastIndex) {
                            HorizontalDivider(
                                thickness = GoatTokens.BorderWidth,
                                color = colors.divider,
                                modifier = Modifier.padding(horizontal = 12.dp),
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun SubagentAvatarStack(
    agents: List<SubagentCallPayload>,
    colors: GoatColorTokens,
) {
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(SUBAGENT_AVATAR_OVERLAP),
    ) {
        agents.take(3).forEach { agent ->
            Box(
                modifier = Modifier
                    .size(SUBAGENT_AVATAR_SIZE)
                    .clip(CircleShape)
                    .background(colors.card, CircleShape)
                    .border(GoatTokens.BorderWidth, colors.border, CircleShape),
                contentAlignment = Alignment.Center,
            ) {
                SubagentProviderMark(providerId = agent.providerId, size = 15.dp, colors = colors)
            }
        }
        if (agents.size > 3) {
            Box(
                modifier = Modifier
                    .size(SUBAGENT_AVATAR_SIZE)
                    .clip(CircleShape)
                    .background(colors.card, CircleShape)
                    .border(GoatTokens.BorderWidth, colors.border, CircleShape),
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    text = "+${agents.size - 3}",
                    style = GoatTokens.TabularNumericStyle,
                    color = colors.foregroundMuted,
                    maxLines = 1,
                )
            }
        }
    }
}

@Composable
private fun SubagentProviderMark(
    providerId: String?,
    size: Dp,
    colors: GoatColorTokens,
) {
    if (!providerId.isNullOrBlank()) {
        GoatProviderGlyph(
            provider = providerId,
            modelId = "",
            size = size,
            renderingMode = GoatGlyphRenderingMode.MONOCHROME,
            tint = colors.foreground,
        )
    } else {
        Icon(
            imageVector = Icons.Outlined.Group,
            contentDescription = null,
            tint = colors.foregroundMuted,
            modifier = Modifier.size(size),
        )
    }
}

@Composable
private fun SubagentMemberRow(
    agent: SubagentCallPayload,
    onOpenChildThread: ((String) -> Unit)?,
) {
    val colors = GoatTheme.colors
    val dotColor = when {
        agent.status.isActive -> colors.focus
        agent.status == SubagentRunStatus.FAILED -> colors.danger
        agent.status == SubagentRunStatus.COMPLETED -> colors.statusOnline
        else -> colors.foregroundMuted
    }
    val statusLabel = subagentStatusLabel(agent.status)
    val openableChild = agent.childThreadId?.takeIf { it.isNotBlank() && onOpenChildThread != null }

    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.MinTouchTarget)
            .clip(RoundedCornerShape(8.dp))
            .let { base ->
                if (openableChild != null) {
                    base.clickable(role = Role.Button, onClick = { onOpenChildThread?.invoke(openableChild) })
                } else {
                    base
                }
            }
            .padding(horizontal = 12.dp, vertical = 12.dp)
            .semantics(mergeDescendants = true) {
                contentDescription = buildString {
                    append("${agent.title}, $statusLabel")
                    if (agent.durationLabel.isNotEmpty()) append(", ${agent.durationLabel}")
                    if (!agent.detail.isNullOrBlank()) append(". ${agent.detail}")
                }
            },
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        verticalAlignment = Alignment.Top,
    ) {
        Box(modifier = Modifier.height(20.dp), contentAlignment = Alignment.Center) {
            Box(
                modifier = Modifier
                    .size(7.dp)
                    .clip(CircleShape)
                    .background(dotColor),
            )
        }
        Column(
            modifier = Modifier.weight(1f),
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
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Text(
                        text = agent.title,
                        style = MaterialTheme.typography.labelLarge,
                        color = colors.foreground,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f, fill = false),
                    )
                    Text(text = "·", style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                    Text(
                        text = statusLabel,
                        style = MaterialTheme.typography.labelMedium,
                        color = dotColor,
                        maxLines = 1,
                    )
                }
                if (agent.durationLabel.isNotEmpty()) {
                    Text(
                        text = agent.durationLabel,
                        style = GoatTokens.TabularNumericStyle,
                        color = colors.foregroundMuted,
                        maxLines = 1,
                    )
                }
                if (openableChild != null) {
                    Icon(
                        imageVector = Icons.AutoMirrored.Rounded.KeyboardArrowRight,
                        contentDescription = stringResource(R.string.label_opens_agent),
                        tint = colors.foregroundMuted,
                        modifier = Modifier.size(14.dp),
                    )
                }
            }
            val showReadOnly = agent.isProviderNative && agent.childThreadId.isNullOrBlank()
            if (showReadOnly || !agent.remoteHost.isNullOrBlank()) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    if (showReadOnly) {
                        ProviderNativeReadOnlyBadge(colors = colors)
                    }
                    if (!agent.remoteHost.isNullOrBlank()) {
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(2.dp),
                        ) {
                            Icon(
                                imageVector = Icons.Outlined.Computer,
                                contentDescription = null,
                                tint = colors.foregroundTertiary,
                                modifier = Modifier.size(12.dp),
                            )
                            Text(
                                text = agent.remoteHost,
                                style = MaterialTheme.typography.bodySmall,
                                color = colors.foregroundTertiary,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                    }
                }
            }
            if (!agent.modelLabel.isNullOrBlank() || !agent.providerId.isNullOrBlank()) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    SubagentProviderMark(providerId = agent.providerId, size = 12.dp, colors = colors)
                    Text(
                        text = agent.modelLabel ?: agent.providerId.orEmpty(),
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
            if (!agent.detail.isNullOrBlank()) {
                Text(
                    text = agent.detail,
                    style = MaterialTheme.typography.bodySmall,
                    color = if (agent.status == SubagentRunStatus.FAILED) colors.danger else colors.foregroundMuted,
                    maxLines = 3,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
    }
}
