package si.goat.mobile.features.prs.detail

import si.goat.mobile.features.prs.ui.pullRequestTranslator
import androidx.compose.ui.res.stringResource
import si.goat.mobile.R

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
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.AddReaction
import androidx.compose.material.icons.rounded.Build
import androidx.compose.material.icons.rounded.Description
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.HorizontalDivider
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
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import si.goat.mobile.features.prs.data.PullRequestReaction
import si.goat.mobile.features.prs.data.PullRequestReactionContent
import si.goat.mobile.features.prs.ui.PullRequestCardGroup
import si.goat.mobile.features.prs.ui.PullRequestCircleButton
import si.goat.mobile.features.prs.ui.PullRequestMenu
import si.goat.mobile.features.prs.ui.PullRequestMenuItem
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/**
 * Reactions on the change request description (RN `PullRequestReactions.tsx:1-140`).
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun PullRequestReactionsRow(
    reactions: List<PullRequestReaction>,
    canReact: Boolean,
    onToggle: (PullRequestReactionContent, Boolean) -> Unit,
    modifier: Modifier = Modifier,
) {
    val tr = pullRequestTranslator()
    if (reactions.isEmpty() && !canReact) return
    val colors = GoatTheme.colors
    var addMenuOpen by remember { mutableStateOf(false) }

    FlowRow(
        modifier = modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.spacedBy(6.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        reactions.forEach { reaction ->
            val badge = si.goat.mobile.features.prs.ui.pullRequestReactionBadgeColors(colors, reaction.viewerHasReacted)
            val borderColor = if (reaction.viewerHasReacted) colors.focus else colors.border
            Surface(
                shape = RoundedCornerShape(50),
                color = badge.background,
                border = BorderStroke(GoatTokens.BorderWidth, borderColor),
                modifier = Modifier
                    .heightIn(min = 32.dp)
                    .semantics {
                        contentDescription = tr(PullRequestReactionsLogic.tooltip(reaction))
                        this.selected = reaction.viewerHasReacted
                    }
                    .clickable(enabled = canReact, role = Role.Button) {
                        onToggle(reaction.content, !reaction.viewerHasReacted)
                    },
            ) {
                Row(
                    modifier = Modifier.padding(horizontal = 10.dp, vertical = 4.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    Text(text = reaction.content.emoji, style = MaterialTheme.typography.bodyMedium)
                    Text(
                        text = reaction.count.toString(),
                        style = GoatTokens.TabularNumericStyle,
                        color = badge.foreground,
                    )
                }
            }
        }
        if (canReact) {
            Box {
                Surface(
                    shape = RoundedCornerShape(50),
                    color = colors.card,
                    border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                    modifier = Modifier
                        .heightIn(min = 32.dp)
                        .semantics { contentDescription = tr("Add a reaction") }
                        .clickable(role = Role.Button) { addMenuOpen = true },
                ) {
                    Box(Modifier.padding(horizontal = 10.dp, vertical = 6.dp), contentAlignment = Alignment.Center) {
                        Icon(
                            imageVector = Icons.Rounded.AddReaction,
                            contentDescription = null,
                            tint = colors.foregroundMuted,
                            modifier = Modifier.size(16.dp),
                        )
                    }
                }
                PullRequestMenu(
                    expanded = addMenuOpen,
                    items = PullRequestReactionsLogic.ORDER.map { content ->
                        val reacted = reactions.any { it.content == content && it.viewerHasReacted }
                        PullRequestMenuItem(
                            id = content.wire,
                            title = "${content.emoji}  ${tr(PullRequestReactionsLogic.name(content))}",
                            checked = reacted,
                        )
                    },
                    onDismiss = { addMenuOpen = false },
                    onSelect = { item ->
                        addMenuOpen = false
                        val content = PullRequestReactionsLogic.ORDER.firstOrNull { it.wire == item.id }
                            ?: return@PullRequestMenu
                        val reacted = reactions.any { it.content == content && it.viewerHasReacted }
                        onToggle(content, !reacted)
                    },
                )
            }
        }
    }
}

/**
 * Android bottom floating action toolbar (RN `PullRequestControls.tsx:107-216`).
 * Watch is strictly an agent task inside the wrench menu (audit U5-18).
 */
@Composable
internal fun PullRequestActionToolbar(
    state: PullRequestDetailUiState,
    pendingReviewCommentCount: Int,
    canDrawReview: Boolean,
    canDrawThread: Boolean,
    onOpenReview: () -> Unit,
    onSelectAgentEvent: (String) -> Unit,
    onOpenFiles: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val tr = pullRequestTranslator()
    val pr = state.detail ?: return
    val colors = GoatTheme.colors
    val canReview = state.permissions.verdicts.isNotEmpty() && canDrawReview
    val pendingReview = canReview && pendingReviewCommentCount > 0
    val showAgentControls = canDrawThread && (state.canAsk || !state.connected) && state.agentReachable
    val canOpenThread = canDrawThread && (state.linkedThreads.isNotEmpty() || (showAgentControls && state.canStartNewThread))
    val shortLabel = state.terminology.shortLabel
    val threadLabel = if (state.linkedThreads.isNotEmpty()) tr("Continue thread") else tr("Work on $shortLabel")
    val primaryLabel = tr(if (pendingReview) tr("Submit review \u00B7 $pendingReviewCommentCount") else threadLabel)
    val chooseThread = PullRequestAgentLogic.needsThreadChooser(state.linkedThreads)
    val agentDisabled = state.connected && state.linkedThreadsLoading && state.linkedThreads.isEmpty()
    val agentActions = PullRequestAgentLogic.actions(pr, state.canWatch).filter { it.task != PullRequestAgentTask.ASK }
    // The wrench opens only a menu with something to run (N7-308): archived-only links and no new-thread
    // destination would leave every item disabled.
    val showAgentMenu = showAgentControls && agentActions.any(state::agentActionEnabled)
    val showPrimary = pendingReview || canOpenThread


    var agentMenuOpen by remember { mutableStateOf(false) }
    var agentThreadPickerTask by remember { mutableStateOf<PullRequestAgentTask?>(null) }
    var primaryThreadMenuOpen by remember { mutableStateOf(false) }

    Box(
        modifier = modifier
            .fillMaxWidth()
            .navigationBarsPadding()
            .padding(horizontal = 16.dp, vertical = 12.dp),
        contentAlignment = Alignment.Center,
    ) {
        Surface(
            shape = RoundedCornerShape(28.dp),
            color = colors.card,
            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
            shadowElevation = 4.dp,
        ) {
            Row(
                modifier = Modifier.padding(horizontal = 8.dp, vertical = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                if (showAgentMenu) {
                    Box {
                        PullRequestCircleButton(
                            icon = Icons.Rounded.Build,
                            contentDescription = tr("$shortLabel agent actions"),
                            enabled = !agentDisabled,
                            onClick = { agentMenuOpen = true },
                        )
                        PullRequestMenu(
                            expanded = agentMenuOpen,
                            items = agentActions.map { item ->
                                PullRequestMenuItem(
                                    id = item.task.wire,
                                    title = tr(item.title),
                                    enabled = !agentDisabled && state.agentActionEnabled(item),
                                )
                            },
                            onDismiss = { agentMenuOpen = false },
                            onSelect = { item ->
                                agentMenuOpen = false
                                val task = agentActions.firstOrNull { it.task.wire == item.id }?.task
                                    ?: return@PullRequestMenu
                                if (chooseThread) {
                                    agentThreadPickerTask = task
                                } else {
                                    onSelectAgentEvent(task.wire)
                                }
                            },
                        )
                        val pickerTask = agentThreadPickerTask
                        if (pickerTask != null) {
                            PullRequestMenu(
                                expanded = true,
                                items = PullRequestAgentLogic.androidThreadMenuItems(
                                    state.linkedThreads,
                                    pickerTask,
                                    state.canAskInNewThread,
                                ),
                                onDismiss = { agentThreadPickerTask = null },
                                onSelect = { item ->
                                    agentThreadPickerTask = null
                                    onSelectAgentEvent(item.id)
                                },
                            )
                        }
                    }
                }
                if (showPrimary) {
                    Box {
                        Button(
                            onClick = {
                                when {
                                    pendingReview -> onOpenReview()
                                    chooseThread -> primaryThreadMenuOpen = true
                                    else -> onSelectAgentEvent(PullRequestAgentTask.ASK.wire)
                                }
                            },
                            enabled = if (pendingReview) true else !agentDisabled,
                            shape = RoundedCornerShape(50),
                            colors = ButtonDefaults.buttonColors(
                                containerColor = colors.primary,
                                contentColor = colors.onPrimary,
                                disabledContainerColor = colors.groupedCard,
                                disabledContentColor = colors.foregroundMuted,
                            ),
                            modifier = Modifier.heightIn(min = 40.dp),
                        ) {
                            Text(
                                text = primaryLabel,
                                style = MaterialTheme.typography.labelLarge,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                        if (!pendingReview && chooseThread) {
                            PullRequestMenu(
                                expanded = primaryThreadMenuOpen,
                                items = PullRequestAgentLogic.androidThreadMenuItems(
                                    state.linkedThreads,
                                    PullRequestAgentTask.ASK,
                                    state.canAskInNewThread,
                                ),
                                onDismiss = { primaryThreadMenuOpen = false },
                                onSelect = { item ->
                                    primaryThreadMenuOpen = false
                                    onSelectAgentEvent(item.id)
                                },
                            )
                        }
                    }
                }
                PullRequestCircleButton(
                    icon = Icons.Rounded.Description,
                    contentDescription = stringResource(R.string.a8_git_changed_files),
                    onClick = onOpenFiles,
                )
            }
        }
    }
}

/** Skeleton loading state (RN `PullRequestOverviewLoading.tsx:1-112`). */
@Composable
internal fun PullRequestOverviewLoading(modifier: Modifier = Modifier) {
    val tr = pullRequestTranslator()
    val colors = GoatTheme.colors
    val loadingStateLabel = stringResource(R.string.common_loading)
    Column(
        modifier = modifier
            .fillMaxWidth()
            .semantics {
                contentDescription = tr("Loading pull request details")
                stateDescription = loadingStateLabel
            },
        verticalArrangement = Arrangement.spacedBy(20.dp),
    ) {
        Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
            SkeletonBar(widthFraction = 0.42f, height = 20.dp)
            SkeletonBar(widthFraction = 0.92f, height = 26.dp)
            SkeletonBar(widthFraction = 0.6f, height = 16.dp)
            SkeletonBar(widthFraction = 0.55f, height = 14.dp)
        }
        PullRequestCardGroup {
            repeat(3) { index ->
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(horizontal = 16.dp, vertical = 14.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    Box(Modifier.size(18.dp).clip(CircleShape).background(colors.groupedCard))
                    SkeletonBar(widthFraction = 0.5f, height = 14.dp, modifier = Modifier.weight(1f))
                    SkeletonBar(widthFraction = 0.2f, height = 12.dp)
                }
                if (index < 2) HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
            }
            HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
            Box(Modifier.fillMaxWidth().padding(12.dp)) {
                Box(
                    Modifier
                        .fillMaxWidth()
                        .height(44.dp)
                        .clip(RoundedCornerShape(12.dp))
                        .background(colors.groupedCard),
                )
            }
        }
        Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Text(text = tr("Description"), style = MaterialTheme.typography.titleMedium, color = colors.foreground)
            SkeletonBar(widthFraction = 1f, height = 14.dp)
            SkeletonBar(widthFraction = 0.95f, height = 14.dp)
            SkeletonBar(widthFraction = 0.72f, height = 14.dp)
        }
    }
}

@Composable
private fun SkeletonBar(widthFraction: Float, height: Dp, modifier: Modifier = Modifier) {
    Box(
        modifier = modifier
            .fillMaxWidth(widthFraction)
            .height(height)
            .clip(RoundedCornerShape(6.dp))
            .background(GoatTheme.colors.groupedCard),
    )
}
