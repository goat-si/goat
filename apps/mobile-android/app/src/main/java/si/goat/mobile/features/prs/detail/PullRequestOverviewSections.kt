package si.goat.mobile.features.prs.detail

import si.goat.mobile.designsystem.components.GoatSelectionContainer
import si.goat.mobile.features.prs.ui.pullRequestTranslator
import si.goat.mobile.designsystem.components.GoatSegmentedControl
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.Layers
import androidx.compose.material.icons.rounded.LocalOffer
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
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
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import java.text.NumberFormat
import si.goat.mobile.features.prs.data.ChangeRequestTerminology
import si.goat.mobile.features.prs.data.PullRequestAction
import si.goat.mobile.features.prs.data.PullRequestActor
import si.goat.mobile.features.prs.data.PullRequestDetail
import si.goat.mobile.features.prs.data.PullRequestStack
import si.goat.mobile.features.prs.data.PullRequestStateTone
import si.goat.mobile.features.prs.data.PullRequestStatus
import si.goat.mobile.features.prs.data.PullRequestTime
import si.goat.mobile.features.prs.data.capitalizeTerm
import si.goat.mobile.features.prs.ui.PullRequestCardGroup
import si.goat.mobile.features.prs.ui.PullRequestMenu
import si.goat.mobile.features.prs.ui.PullRequestMenuItem
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/**
 * Identity block: status menu, diff stats, file count, selectable title, author & updated time,
 * tappable branch copy chips (RN `PullRequestIdentity.tsx:1-76`, `PullRequestStatusRows.tsx:58-107`).
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun PullRequestIdentitySection(
    pr: PullRequestDetail,
    availableStatusActions: List<PullRequestAction>,
    onSelectStatusAction: (PullRequestAction) -> Unit,
    onCopyBranch: (String) -> Unit,
    modifier: Modifier = Modifier,
) {
    val tr = pullRequestTranslator()
    val colors = GoatTheme.colors
    val terminology = ChangeRequestTerminology.forProvider(pr.provider)
    val status = PullRequestStatus.state(pr.state, pr.isDraft)
    val (statusFg, statusBg) = stateToneColors(status.tone)
    var statusMenuOpen by remember { mutableStateOf(false) }

    Column(modifier = modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(10.dp)) {
        FlowRow(
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Box(Modifier.align(Alignment.CenterVertically)) {
                val hasMenu = availableStatusActions.isNotEmpty()
                val label = tr("${terminology.singular.capitalizeTerm()} status, ${status.label}")
                Row(
                    modifier = Modifier
                        .clip(RoundedCornerShape(50))
                        .background(statusBg)
                        .then(
                            if (hasMenu) {
                                Modifier
                                    .semantics { contentDescription = label }
                                    .clickable(role = Role.Button) { statusMenuOpen = true }
                            } else {
                                Modifier.semantics { contentDescription = label }
                            },
                        )
                        .padding(horizontal = 10.dp, vertical = 5.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    Text(
                        text = tr(status.label),
                        style = MaterialTheme.typography.labelMedium,
                        color = statusFg,
                    )
                    if (hasMenu) {
                        Icon(
                            imageVector = Icons.Rounded.KeyboardArrowDown,
                            contentDescription = null,
                            tint = statusFg,
                            modifier = Modifier.size(14.dp),
                        )
                    }
                }
                if (hasMenu) {
                    PullRequestMenu(
                        expanded = statusMenuOpen,
                        items = availableStatusActions.map { action ->
                            PullRequestMenuItem(
                                id = action.wire,
                                title = tr(PullRequestActionsLogic.actionLabel(action, terminology)),
                                destructive = action == PullRequestAction.CLOSE,
                            )
                        },
                        onDismiss = { statusMenuOpen = false },
                        onSelect = { item ->
                            statusMenuOpen = false
                            availableStatusActions.firstOrNull { it.wire == item.id }?.let(onSelectStatusAction)
                        },
                    )
                }
            }
            PullRequestDiffStats(
                additions = pr.additions,
                deletions = pr.deletions,
                modifier = Modifier.align(Alignment.CenterVertically),
            )
            Text(
                text = if (pr.changedFiles == 1) tr("1 file") else tr("${pr.changedFiles} files"),
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
                modifier = Modifier.align(Alignment.CenterVertically),
            )
        }

        GoatSelectionContainer {
            Text(
                text = pr.title,
                style = MaterialTheme.typography.headlineSmall,
                color = colors.foreground,
                modifier = Modifier.semantics { heading() },
            )
        }

        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            PullRequestAvatar(actor = pr.author, size = 22.dp)
            Text(
                text = pr.author?.login ?: tr("Unknown author"),
                style = MaterialTheme.typography.labelMedium,
                color = colors.foreground,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
            Text(
                text = tr("Updated ${PullRequestTime.relative(pr.updatedAt)} ago"),
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
                maxLines = 1,
            )
        }

        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Text(
                text = pr.baseBranch,
                style = GoatTokens.MonoStyle,
                color = colors.foregroundMuted,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier
                    .widthIn(max = 160.dp)
                    .clip(RoundedCornerShape(6.dp))
                    .semantics { contentDescription = tr("Copy base branch ${pr.baseBranch}") }
                    .clickable(role = Role.Button) { onCopyBranch(pr.baseBranch) }
                    .padding(vertical = 2.dp),
            )
            Icon(
                imageVector = Icons.AutoMirrored.Rounded.ArrowBack,
                contentDescription = null,
                tint = colors.foregroundMuted,
                modifier = Modifier.size(13.dp),
            )
            Text(
                text = pr.headBranch,
                style = GoatTokens.MonoStyle,
                color = colors.foregroundMuted,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier
                    .weight(1f, fill = false)
                    .clip(RoundedCornerShape(6.dp))
                    .semantics { contentDescription = tr("Copy head branch ${pr.headBranch}") }
                    .clickable(role = Role.Button) { onCopyBranch(pr.headBranch) }
                    .padding(vertical = 2.dp),
            )
        }
    }
}

/**
 * Capsule segmented control for Overview / optional Guide / Activity (RN `SegmentedControl.tsx:1-89`,
 * `PullRequestRouteScreen.tsx:758-769`).
 */
@Composable
internal fun PullRequestSegmentedControl(
    selectedTab: PullRequestDetailTab,
    showGuide: Boolean,
    onSelect: (PullRequestDetailTab) -> Unit,
    modifier: Modifier = Modifier,
) {
    val tr = pullRequestTranslator()
    val options = remember(showGuide, tr) {
        buildList {
            add(PullRequestDetailTab.OVERVIEW to tr("Overview"))
            if (showGuide) add(PullRequestDetailTab.GUIDE to tr("Guide"))
            add(PullRequestDetailTab.ACTIVITY to tr("Activity"))
        }
    }
    // Lane A4's shared segmented control (iOS capsule shape).
    GoatSegmentedControl(
        options = options.map { it.second },
        selectedIndex = options.indexOfFirst { it.first == selectedTab }.coerceAtLeast(0),
        onSelect = { index -> onSelect(options[index].first) },
        modifier = modifier.fillMaxWidth(),
    )
}

/**
 * Stack membership card with layer navigation (RN `PullRequestStackCard.tsx:1-102`).
 */
@Composable
internal fun PullRequestStackCard(
    currentNumber: Int,
    stack: PullRequestStack?,
    isFresh: Boolean,
    canOpenLayer: (Int) -> Boolean,
    onOpenLayer: (Int) -> Unit,
    modifier: Modifier = Modifier,
) {
    val tr = pullRequestTranslator()
    if (stack == null) return
    val colors = GoatTheme.colors
    var expanded by remember { mutableStateOf(false) }
    val position = stack.layers.indexOfFirst { it.number == currentNumber } + 1
    val total = stack.layers.size
    val a11y = if (isFresh) {
        tr("Stack, $position of $total")
    } else {
        tr("Stack, $position of $total, showing saved stack")
    }

    PullRequestCardGroup(modifier = modifier) {
        PullRequestCardRow(
            title = tr("Stack"),
            icon = Icons.Rounded.Layers,
            value = tr("$position of $total"),
            accessibilityLabel = a11y,
            expanded = expanded,
            onClick = { expanded = !expanded },
            showDivider = expanded,
        )
        if (expanded) {
            stack.layers.forEachIndexed { index, layer ->
                val isCurrent = layer.number == currentNumber
                val status = PullRequestStatus.state(layer.state, layer.isDraft)
                val (toneColor, _) = stateToneColors(status.tone)
                val openable = !isCurrent && canOpenLayer(layer.number)
                PullRequestCardRow(
                    title = layer.title ?: layer.headBranch,
                    icon = Icons.Rounded.Layers,
                    iconTint = toneColor,
                    value = tr(if (isCurrent) tr("Current") else status.label),
                    detail = "#${layer.number} \u00B7 " + tr("${index + 1} of $total"),
                    onClick = if (openable) ({ onOpenLayer(layer.number) }) else null,
                    showDivider = index < stack.layers.lastIndex,
                    modifier = if (isCurrent) Modifier.background(colors.groupedCard) else Modifier,
                )
            }
            Text(
                text = tr("Base: ${stack.base}. Open a layer to review it or merge the stack through that layer."),
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
                modifier = Modifier.padding(horizontal = 16.dp, vertical = 12.dp),
            )
        }
    }
}

/**
 * Labels wrap row with optional Edit / Add labels chip (RN `PullRequestLabels.tsx:1-60`).
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun PullRequestLabelsSection(
    pr: PullRequestDetail,
    canEdit: Boolean,
    canDrawLabels: Boolean,
    onEditLabels: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val tr = pullRequestTranslator()
    val editable = canEdit && canDrawLabels && pr.capabilities.labels && pr.viewerPermissions.labels != false
    if (pr.labels.isEmpty() && !editable) return
    val colors = GoatTheme.colors
    FlowRow(
        modifier = modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        pr.labels.forEach { label ->
            val argb = PullRequestActionsLogic.parseLabelColorArgb(label.color)
            val tint = argb?.let(::Color)
            val badge = si.goat.mobile.features.prs.ui.pullRequestLabelBadgeColors(colors, tint)
            Row(
                modifier = Modifier
                    .clip(RoundedCornerShape(50))
                    .background(badge.background)
                    .padding(horizontal = 10.dp, vertical = 5.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                if (badge.dot != null) {
                    Box(Modifier.size(6.dp).clip(CircleShape).background(badge.dot))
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
        if (editable) {
            Row(
                modifier = Modifier
                    .clip(RoundedCornerShape(50))
                    .background(colors.groupedCard)
                    .semantics { contentDescription = tr("Edit labels") }
                    .clickable(role = Role.Button, onClick = onEditLabels)
                    .padding(horizontal = 10.dp, vertical = 5.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(5.dp),
            ) {
                Icon(
                    imageVector = Icons.Rounded.LocalOffer,
                    contentDescription = null,
                    tint = colors.foregroundMuted,
                    modifier = Modifier.size(13.dp),
                )
                Text(
                    text = if (pr.labels.isNotEmpty()) tr("Edit") else tr("Add labels"),
                    style = MaterialTheme.typography.labelMedium,
                    color = colors.foreground,
                )
            }
        }
    }
}

@Composable
internal fun PullRequestAvatar(actor: PullRequestActor?, size: Dp = 24.dp, modifier: Modifier = Modifier) {
    val initial = actor?.login?.firstOrNull()?.uppercaseChar()?.toString() ?: "?"
    Box(
        modifier = modifier
            .size(size)
            .clip(CircleShape)
            .background(GoatTheme.colors.groupedCard),
        contentAlignment = Alignment.Center,
    ) {
        Text(
            text = initial,
            style = MaterialTheme.typography.labelMedium,
            color = GoatTheme.colors.foregroundMuted,
            maxLines = 1,
        )
    }
}

@Composable
internal fun PullRequestDiffStats(additions: Int, deletions: Int, modifier: Modifier = Modifier) {
    val colors = GoatTheme.colors
    val formatter = remember { NumberFormat.getIntegerInstance() }
    Row(modifier = modifier, horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
        if (additions > 0 || deletions == 0) {
            Text(
                text = "+${formatter.format(additions)}",
                style = GoatTokens.TabularNumericStyle,
                color = colors.diffAddForeground,
            )
        }
        if (deletions > 0 || additions == 0) {
            Text(
                text = "\u2212${formatter.format(deletions)}",
                style = GoatTokens.TabularNumericStyle,
                color = colors.diffRemoveForeground,
            )
        }
    }
}

@Composable
internal fun stateToneColors(tone: PullRequestStateTone): Pair<Color, Color> {
    val badge = si.goat.mobile.features.prs.ui.pullRequestStateBadgeColors(GoatTheme.colors, tone)
    return badge.foreground to badge.background
}
