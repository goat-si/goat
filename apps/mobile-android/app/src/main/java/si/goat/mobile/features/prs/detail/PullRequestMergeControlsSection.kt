package si.goat.mobile.features.prs.detail

import si.goat.mobile.features.prs.ui.pullRequestTranslator
import androidx.compose.foundation.background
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
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.MergeType
import androidx.compose.material.icons.rounded.CheckCircle
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material.icons.rounded.Schedule
import androidx.compose.material.icons.rounded.WarningAmber
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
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
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.features.prs.data.PullRequestAction
import si.goat.mobile.features.prs.data.PullRequestDetail
import si.goat.mobile.features.prs.data.PullRequestMergeMethod
import si.goat.mobile.features.prs.data.PullRequestState
import si.goat.mobile.features.prs.ui.PullRequestMenu
import si.goat.mobile.features.prs.ui.PullRequestMenuItem
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/**
 * Merge SplitButton + method/auto-merge dropdown + unavailable reason (RN `PullRequestMergeControls.tsx:1-280`).
 */
@Composable
internal fun PullRequestMergeControls(
    state: PullRequestDetailUiState,
    pr: PullRequestDetail,
    onSelectMethod: (PullRequestMergeMethod) -> Unit,
    onPerformImmediateAction: (PullRequestAction) -> Unit,
    onConfirmMerge: (PullRequestAction, PullRequestMergeMethod?) -> Unit,
    onRetryStack: () -> Unit,
) {
    val tr = pullRequestTranslator()
    val colors = GoatTheme.colors
    val terminology = state.terminology
    val methods = PullRequestActionsLogic.allowedMergeMethods(pr)
    val method = PullRequestActionsLogic.resolveMergeMethod(pr, state.selectedMergeMethod, null, null)
    val scope = state.stack?.let { PullRequestStackLogic.mergeScope(it, pr.number, terminology) }
    val canMergeSingle = PullRequestStackLogic.singleMergeAllowed(
        supportsStackActions = state.supportsStackActions,
        hasStack = state.stack != null,
        isFresh = state.stackFresh,
    )
    val checkingStack = state.connected && state.supportsStackActions && !state.stackFresh && state.stackError == null
    val reason = when {
        !state.connected -> tr("Reconnect to merge.")
        else -> PullRequestActionsLogic.mergeUnavailableReason(pr, state.permissions.canWrite, terminology)
            ?: when {
                state.stack != null -> when {
                    !state.supportsStackActions -> tr("This environment can display stacks but cannot merge them.")
                    !state.stackFresh -> tr("Refresh the stack before merging.")
                    else -> scope?.reason
                }
                !canMergeSingle -> if (state.stackError != null) {
                    tr("Couldn't check stack membership. Refresh before merging.")
                } else {
                    tr("Checking stack membership\u2026")
                }
                else -> null
            }
    }
    val canMerge = !state.mergeBusy && method != null && reason == null
    val label = when {
        method == null -> tr("Merge unavailable")
        scope != null && scope.layers.size > 1 ->
            "${PullRequestActionsLogic.mergeMethodTitle(method)} stack (${scope.layers.size})"
        else -> PullRequestActionsLogic.mergeMethodTitle(method)
    }
    val nextAction = when {
        pr.state == PullRequestState.CLOSED -> PullRequestAction.REOPEN
        pr.state == PullRequestState.OPEN && pr.isDraft -> PullRequestAction.READY
        else -> null
    }
    val status = PullRequestActionsLogic.mergeControlStatus(
        pr = pr,
        actionAvailable = nextAction != null && state.isActionAvailable(nextAction),
        checkingStack = checkingStack,
        busy = state.mergeBusy,
        terminology = terminology,
    )
    val autoAction = if (pr.autoMergeEnabled == true) {
        PullRequestAction.DISABLE_AUTO_MERGE
    } else {
        PullRequestAction.ENABLE_AUTO_MERGE
    }
    val canAutoMerge = !state.mergeBusy &&
        (autoAction == PullRequestAction.DISABLE_AUTO_MERGE || (state.stack == null && canMergeSingle)) &&
        state.permissions.canWrite &&
        PullRequestActionsLogic.canPerform(pr, autoAction)

    val buttonLabel = when {
        state.mergeBusy || state.actionBusy -> tr("Working\u2026")
        !state.connected -> tr("Reconnect to merge")
        status != null -> status.label
        else -> label
    }
    val primaryDisabled = if (status?.action != null) state.actionBusy else (!canMerge || status != null)
    val loading = state.mergeBusy || state.actionBusy || (status?.action == null && checkingStack)
    val menuItems = if (status?.final == true) {
        emptyList()
    } else {
        buildList {
            methods.forEach { m ->
                add(
                    PullRequestMenuItem(
                        id = m.wire,
                        title = tr(PullRequestActionsLogic.mergeMethodTitle(m)),
                        checked = m == method,
                        enabled = canMerge || canAutoMerge,
                    ),
                )
            }
            if (canAutoMerge) {
                add(
                    PullRequestMenuItem(
                        id = autoAction.wire,
                        title = if (pr.autoMergeEnabled == true) tr("Disable auto-merge") else tr("Enable auto-merge"),
                    ),
                )
            }
        }
    }
    var menuOpen by remember { mutableStateOf(false) }

    Column(Modifier.fillMaxWidth()) {
        HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
        Column(Modifier.fillMaxWidth().padding(12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            val active = !primaryDisabled
            val containerColor = if (active) colors.primary else colors.groupedCard
            val contentColor = if (active) colors.onPrimary else colors.foregroundMuted
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .clip(RoundedCornerShape(12.dp))
                    .background(containerColor),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Row(
                    modifier = Modifier
                        .weight(1f)
                        .heightIn(min = 44.dp)
                        .semantics { contentDescription = tr(buttonLabel) }
                        .clickable(enabled = active, role = Role.Button) {
                            if (status?.action != null) {
                                onPerformImmediateAction(status.action)
                            } else if (PullRequestActionsLogic.canExecuteImmediateMerge(pr, canMerge)) {
                                onConfirmMerge(PullRequestAction.MERGE, method)
                            }
                        }
                        .padding(horizontal = 12.dp, vertical = 10.dp),
                    horizontalArrangement = Arrangement.Center,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    if (loading) {
                        CircularProgressIndicator(
                            modifier = Modifier.size(16.dp),
                            strokeWidth = 2.dp,
                            color = contentColor,
                        )
                    } else {
                        Icon(
                            imageVector = when {
                                status?.action == PullRequestAction.READY -> Icons.Rounded.CheckCircle
                                status?.action == PullRequestAction.REOPEN -> Icons.Rounded.Refresh
                                status?.isConflicting == true -> Icons.Rounded.WarningAmber
                                status?.autoMergePending == true -> Icons.Rounded.Schedule
                                else -> Icons.AutoMirrored.Rounded.MergeType
                            },
                            contentDescription = null,
                            tint = contentColor,
                            modifier = Modifier.size(16.dp),
                        )
                    }
                    Box(Modifier.width(8.dp))
                    Text(
                        text = tr(buttonLabel),
                        style = MaterialTheme.typography.labelLarge,
                        color = contentColor,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                if (menuItems.isNotEmpty()) {
                    val menuEnabled = menuItems.any { it.enabled }
                    Box(Modifier.width(1.dp).height(28.dp).background(colors.divider.copy(alpha = 0.5f)))
                    Box {
                        Box(
                            modifier = Modifier
                                .size(width = 44.dp, height = 44.dp)
                                .semantics { contentDescription = tr("Merge options") }
                                .clickable(enabled = menuEnabled, role = Role.Button) { menuOpen = true },
                            contentAlignment = Alignment.Center,
                        ) {
                            Icon(
                                imageVector = Icons.Rounded.KeyboardArrowDown,
                                contentDescription = null,
                                tint = contentColor,
                                modifier = Modifier.size(18.dp),
                            )
                        }
                        PullRequestMenu(
                            expanded = menuOpen,
                            items = menuItems,
                            onDismiss = { menuOpen = false },
                            onSelect = { item ->
                                menuOpen = false
                                val chosenMethod = methods.firstOrNull { it.wire == item.id }
                                if (chosenMethod != null) {
                                    onSelectMethod(chosenMethod)
                                } else if (item.id == autoAction.wire && canAutoMerge) {
                                    onConfirmMerge(autoAction, method)
                                }
                            },
                        )
                    }
                }
            }
            if (state.connected && status == null && reason != null) {
                Text(
                    text = tr.message(reason),
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                    modifier = Modifier.padding(horizontal = 4.dp),
                )
            }
            if (state.stackError != null && state.supportsStackActions) {
                TextButton(onClick = onRetryStack) {
                    Text(
                        text = tr("Retry stack lookup"),
                        style = MaterialTheme.typography.labelLarge,
                        color = colors.foreground,
                    )
                }
            }
        }
    }
}
