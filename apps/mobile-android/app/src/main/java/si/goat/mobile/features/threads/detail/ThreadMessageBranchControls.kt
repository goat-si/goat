package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.CallSplit
import androidx.compose.material.icons.automirrored.outlined.KeyboardArrowLeft
import androidx.compose.material.icons.automirrored.outlined.KeyboardArrowRight
import androidx.compose.material.icons.automirrored.outlined.Undo
import androidx.compose.material.icons.outlined.Edit
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.flow.map
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatType
import si.goat.mobile.designsystem.theme.cardAlt
import si.goat.mobile.features.threads.ThreadFeedItem

/** The thread whose branches the message rows change. Null outside the thread feed. */
internal val LocalThreadBranchControls = staticCompositionLocalOf<ThreadBranchController?> { null }

private const val DISABLED_ALPHA = 0.4f
private val BannerRadius = 14.dp

@Composable
internal fun rememberThreadBranchControls(
    session: ThreadScreenSession,
    draftStore: ThreadDraftStore?,
    onOpenThread: ((String) -> Unit)?,
): ThreadBranchController {
    val context = LocalContext.current
    val controller = remember(session) {
        ThreadBranchRequests.attach(context)
        ThreadBranchController.of(session) {
            ThreadBranchController(
                coreClient = session.coreClient, threadKey = session.threadKey, scope = session.scope, drafts = draftStore,
                canOperate = session.feedController.uiState.map { it.canOperateThread },
                onFeedback = session.viewModel::showFeedback, text = { session.resources.getString(it) },
            )
        }
    }
    SideEffect { controller.onOpenThread = onOpenThread }
    return controller
}

/** Edit and Fork in the footer of a user message, before Copy (web `TimelineUserMessageRow.tsx:760-764`). */
@Composable
internal fun ThreadUserMessageBranchFooterActions(item: ThreadFeedItem) {
    val controls = LocalThreadBranchControls.current ?: return
    val state by controls.state.collectAsStateWithLifecycle()
    val forkPoint = state.forkPoint(item.id).takeIf { controls.onOpenThread != null && state.canOperate }
    val canEdit = state.editRunId(item.id) != null
    if (!canEdit && forkPoint == null) return
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
        if (canEdit) {
            BranchIconButton(
                icon = Icons.Outlined.Edit, label = stringResource(R.string.b23_branch_edit), enabled = state.canUseControls,
                onClick = { controls.beginEdit(item.id, ComposerContextDisplay.forDraft(item.body)) },
            )
        }
        if (forkPoint != null) {
            BranchIconButton(
                icon = Icons.AutoMirrored.Outlined.CallSplit, label = stringResource(R.string.b23_branch_fork),
                enabled = forkPoint is ThreadForkPoint.After && state.canFork,
                unavailableReason = when (forkPoint) {
                    is ThreadForkPoint.After -> null
                    ThreadForkPoint.FirstMessage -> stringResource(R.string.b23_branch_fork_first)
                    ThreadForkPoint.NotLoaded -> stringResource(R.string.b23_branch_fork_not_loaded)
                },
                onClick = { controls.fork(item) },
            )
        }
    }
}

/** `< 1 / 2 >` under a user message that has other versions (web `BranchSwitcher.tsx`). */
@Composable
internal fun ThreadMessageBranchSwitcherPill(messageId: String, modifier: Modifier = Modifier) {
    val controls = LocalThreadBranchControls.current ?: return
    val state by controls.state.collectAsStateWithLifecycle()
    val siblings = state.siblings(messageId) ?: return
    ThreadBranchSwitcher(siblings, enabled = state.canUseControls, onSwitch = controls::switchBranch, modifier = modifier)
}

@Composable
internal fun ThreadBranchSwitcher(siblings: ThreadBranchSiblings, enabled: Boolean, onSwitch: (String) -> Unit, modifier: Modifier = Modifier) {
    val colors = GoatTheme.colors
    val position = stringResource(R.string.b23_branch_position, siblings.index, siblings.runIds.size)
    Row(
        modifier = modifier
            .padding(top = 2.dp, bottom = 4.dp)
            .clip(CircleShape)
            .background(colors.cardAlt)
            .border(GoatLayout.BorderWidth, colors.border, CircleShape)
            .testTag("thread-branch-switcher"),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        BranchIconButton(
            icon = Icons.AutoMirrored.Outlined.KeyboardArrowLeft, label = stringResource(R.string.b23_branch_previous),
            enabled = enabled && siblings.previousRunId != null, onClick = { siblings.previousRunId?.let(onSwitch) },
        )
        Text(
            text = "${siblings.index} / ${siblings.runIds.size}",
            style = GoatType.Badge.copy(fontFeatureSettings = "tnum"), color = colors.foregroundMuted,
            modifier = Modifier.semantics { contentDescription = position },
        )
        BranchIconButton(
            icon = Icons.AutoMirrored.Outlined.KeyboardArrowRight, label = stringResource(R.string.b23_branch_next),
            enabled = enabled && siblings.nextRunId != null, onClick = { siblings.nextRunId?.let(onSwitch) },
        )
    }
}

/**
 * Above the composer while the thread is rewound and nothing was sent yet, or while the branch it is on is not loaded
 * (iOS `ThreadRewoundBranchBannerView`).
 */
@Composable
internal fun ThreadRewoundBranchBanner(controls: ThreadBranchController) {
    val state by controls.state.collectAsStateWithLifecycle()
    val isMissing = state.projection.isActiveBranchMissing
    val target = state.projection.rejoinRunId?.takeIf { state.showsControls }
    if (!isMissing && target == null) return
    ThreadRewoundBranchBannerContent(isMissing, state.canUseControls, onReturn = target?.let { { controls.switchBranch(it) } })
}

@Composable
internal fun ThreadRewoundBranchBannerContent(isActiveBranchMissing: Boolean, enabled: Boolean, onReturn: (() -> Unit)?) {
    val colors = GoatTheme.colors
    val shape = RoundedCornerShape(BannerRadius)
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp, vertical = 4.dp)
            .background(colors.cardAlt, shape)
            .border(GoatLayout.BorderWidth, colors.border, shape)
            .heightIn(min = GoatLayout.MinTouchTarget)
            .padding(start = 14.dp, end = 4.dp)
            .testTag("thread-rewound-banner"),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Icon(Icons.AutoMirrored.Outlined.Undo, contentDescription = null, tint = colors.foregroundMuted, modifier = Modifier.size(16.dp))
        Text(
            text = stringResource(if (isActiveBranchMissing) R.string.b23_branch_not_loaded else R.string.b23_branch_rewound),
            style = GoatType.Caption, color = colors.foregroundMuted,
            modifier = Modifier.weight(1f).padding(vertical = 8.dp).semantics { liveRegion = LiveRegionMode.Polite },
        )
        if (onReturn != null) {
            TextButton(onClick = onReturn, enabled = enabled) {
                Text(
                    stringResource(R.string.b23_branch_return), style = GoatType.Caption, fontWeight = FontWeight.SemiBold,
                    color = colors.foreground, modifier = Modifier.alpha(if (enabled) 1f else DISABLED_ALPHA),
                )
            }
        }
    }
}

/** Same size as the other footer buttons. Compose widens the touch area to 48dp by itself. */
@Composable
private fun BranchIconButton(icon: ImageVector, label: String, enabled: Boolean, onClick: () -> Unit, unavailableReason: String? = null) {
    Box(
        modifier = Modifier
            .size(32.dp)
            .clip(CircleShape)
            .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
            .semantics {
                contentDescription = label
                unavailableReason?.let { stateDescription = it }
            },
        contentAlignment = Alignment.Center,
    ) {
        Icon(
            icon, contentDescription = null, tint = GoatTheme.colors.foregroundMuted,
            modifier = Modifier.size(15.dp).alpha(if (enabled) 1f else DISABLED_ALPHA),
        )
    }
}
