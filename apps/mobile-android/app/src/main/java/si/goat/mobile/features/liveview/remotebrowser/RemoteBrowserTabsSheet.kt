package si.goat.mobile.features.liveview.remotebrowser

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.DesktopWindows
import androidx.compose.material.icons.rounded.DisabledByDefault
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.Public
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.SwipeToDismissBox
import androidx.compose.material3.SwipeToDismissBoxValue
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.material3.rememberSwipeToDismissBoxState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatConfirmDialog
import si.goat.mobile.designsystem.components.GoatHeaderCircleButton
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/**
 * 100% opaque Tab Management Sheet (`INV-06`, `PHIL-01`, `PHIL-04`), 1:1 mirror of iOS `RemoteBrowserTabsSheet.swift`:
 * - Positional tab titles (`Rule 6`) + owner cues (`에이전트 탭` vs `내 컴퓨터 탭은 PC에서 닫기`).
 * - Per-tab close (`×` + end-to-start swipe) for agent tabs behind confirmation.
 * - `+ 새 탭 열기` and `에이전트 탭 모두 닫기 (N)` actions.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun RemoteBrowserTabsSheet(
    state: RemoteBrowserUiState,
    onSelectTab: (String) -> Unit,
    onCloseTab: (String) -> Unit,
    onCloseAllAgentTabs: () -> Unit,
    onNewTab: (() -> Unit)?,
    onDismiss: () -> Unit,
) {
    val colors = GoatTheme.colors
    var pendingCloseTabId by remember { mutableStateOf<String?>(null) }
    var confirmsCloseAll by remember { mutableStateOf(false) }

    pendingCloseTabId?.let { tabId ->
        GoatConfirmDialog(
            title = stringResource(R.string.hb_browser_close_tab_title),
            message = stringResource(R.string.hb_browser_close_tab_message),
            confirmLabel = stringResource(R.string.b21_a14_close_tab),
            dismissLabel = stringResource(R.string.action_cancel),
            onConfirm = {
                pendingCloseTabId = null
                onCloseTab(tabId)
            },
            onDismiss = { pendingCloseTabId = null },
        )
    }

    val agentCount = state.agentTabs.size
    if (confirmsCloseAll && agentCount > 0) {
        val machine = state.remoteMachineName?.takeIf { it.isNotBlank() } ?: stringResource(R.string.secondary_ux_this_machine)
        GoatConfirmDialog(
            title = stringResource(R.string.secondary_ux_close_all_agent_tabs_title, agentCount),
            message = stringResource(R.string.secondary_ux_close_all_agent_tabs_message, machine),
            confirmLabel = stringResource(R.string.secondary_ux_close_all_agent_tabs, agentCount),
            dismissLabel = stringResource(R.string.action_cancel),
            onConfirm = {
                confirmsCloseAll = false
                onCloseAllAgentTabs()
                if (state.tabs.size <= agentCount) onDismiss()
            },
            onDismiss = { confirmsCloseAll = false },
        )
    }

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = colors.screen,
        shape = RoundedCornerShape(topStart = GoatTokens.SheetRadius, topEnd = GoatTokens.SheetRadius),
    ) {
        RemoteBrowserTabsSheetContent(
            state = state,
            onSelectTab = onSelectTab,
            onRequestCloseTab = { pendingCloseTabId = it },
            onRequestCloseAll = { confirmsCloseAll = true },
            onNewTab = onNewTab,
            onDismiss = onDismiss,
        )
    }
}

@Composable
internal fun RemoteBrowserTabsSheetContent(
    state: RemoteBrowserUiState,
    onSelectTab: (String) -> Unit,
    onRequestCloseTab: (String) -> Unit,
    onRequestCloseAll: () -> Unit,
    onNewTab: (() -> Unit)?,
    onDismiss: () -> Unit,
) {
    val colors = GoatTheme.colors
    val agentCount = state.agentTabs.size
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .verticalScroll(rememberScrollState())
            .padding(horizontal = 16.dp)
            .padding(bottom = 16.dp)
            .navigationBarsPadding()
            .testTag("remote-browser-tabs-sheet"),
    ) {
        Row(
            modifier = Modifier.fillMaxWidth().padding(bottom = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text = stringResource(R.string.w11f_remote_tabs),
                fontSize = 17.sp,
                lineHeight = 22.sp,
                fontWeight = FontWeight.SemiBold,
                color = colors.foreground,
                modifier = Modifier.weight(1f).semantics { heading() },
            )
            GoatHeaderCircleButton(
                icon = Icons.Rounded.KeyboardArrowDown,
                contentDescription = stringResource(R.string.secondary_ux_collapse_view),
                onClick = onDismiss,
            )
        }

        if (state.tabs.isEmpty()) {
            Text(
                text = stringResource(R.string.b26_live_no_tabs),
                fontSize = 14.sp,
                lineHeight = 20.sp,
                color = colors.foregroundMuted,
                modifier = Modifier.padding(vertical = 12.dp),
            )
        } else {
            val browserLabel = stringResource(R.string.w11f_remote_browser)
            state.tabs.forEachIndexed { index, tab ->
                val isSelected = tab.tabId == state.selectedTabId
                val closability = state.closabilityFor(tab.tabId)
                val title = remoteBrowserTabTitle(browserLabel, index)
                val subtitle = when (tab.owner) {
                    RemoteBrowserTabOwner.AGENT -> stringResource(R.string.secondary_ux_agent_tab_badge)
                    RemoteBrowserTabOwner.PERSON -> stringResource(R.string.secondary_ux_pc_tab_explainer)
                    RemoteBrowserTabOwner.OTHER -> stringResource(R.string.secondary_ux_unknown_tab_badge)
                }
                TabSheetRow(
                    tab = tab,
                    title = title,
                    subtitle = subtitle,
                    isSelected = isSelected,
                    isClosable = closability.isClosable && state.closingTabId == null,
                    onSelect = { onSelectTab(tab.tabId); onDismiss() },
                    onRequestClose = { onRequestCloseTab(tab.tabId) },
                )
                HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.border)
            }
        }

        if (onNewTab != null) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .clickable(role = Role.Button) { onDismiss(); onNewTab() }
                    .testTag("remote-browser-sheet-new-tab"),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Icon(Icons.Rounded.Add, null, tint = colors.foreground, modifier = Modifier.size(18.dp))
                Text(
                    text = stringResource(R.string.b25_a4_new_tab),
                    fontSize = 15.sp,
                    lineHeight = 20.sp,
                    fontWeight = FontWeight.SemiBold,
                    color = colors.foreground,
                )
            }
        }

        if (agentCount >= 2 && state.phoneMayOperate && state.hostAdvertisesControl && state.liveAccess == RemoteBrowserLiveAccess.CONTROL) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .clickable(enabled = state.closingTabId == null, role = Role.Button) { onRequestCloseAll() }
                    .testTag("remote-browser-sheet-close-all"),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Icon(Icons.Rounded.DisabledByDefault, null, tint = colors.danger, modifier = Modifier.size(18.dp))
                Text(
                    text = stringResource(R.string.secondary_ux_close_all_agent_tabs, agentCount),
                    fontSize = 15.sp,
                    lineHeight = 20.sp,
                    fontWeight = FontWeight.SemiBold,
                    color = colors.danger,
                )
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun TabSheetRow(
    tab: RemoteBrowserTab,
    title: String,
    subtitle: String,
    isSelected: Boolean,
    isClosable: Boolean,
    onSelect: () -> Unit,
    onRequestClose: () -> Unit,
) {
    val colors = GoatTheme.colors
    val content: @Composable () -> Unit = {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .background(colors.screen)
                .heightIn(min = GoatTokens.MinTouchTarget)
                .clickable(role = Role.Button, onClick = onSelect)
                .padding(vertical = 8.dp, horizontal = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Icon(
                imageVector = if (tab.owner == RemoteBrowserTabOwner.PERSON) Icons.Rounded.DesktopWindows else Icons.Rounded.Public,
                contentDescription = null,
                tint = if (isSelected) colors.foreground else colors.foregroundMuted,
                modifier = Modifier.size(18.dp),
            )
            Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(
                    text = title,
                    fontSize = 15.sp,
                    lineHeight = 20.sp,
                    fontWeight = if (isSelected) FontWeight.SemiBold else FontWeight.Normal,
                    color = colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                Text(
                    text = subtitle,
                    fontSize = 12.sp,
                    lineHeight = 16.sp,
                    color = colors.foregroundMuted,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            if (isSelected) {
                Icon(
                    Icons.Rounded.Check,
                    contentDescription = stringResource(R.string.w11f_remote_selected),
                    tint = colors.foreground,
                    modifier = Modifier.size(18.dp),
                )
            }
            if (isClosable) {
                IconButton(
                    onClick = onRequestClose,
                    modifier = Modifier.size(GoatTokens.MinTouchTarget).testTag("remote-browser-sheet-close-${tab.tabId}"),
                ) {
                    Icon(
                        imageVector = Icons.Rounded.Close,
                        contentDescription = stringResource(R.string.b21_a14_close_tab),
                        tint = colors.foregroundMuted,
                        modifier = Modifier.size(18.dp),
                    )
                }
            }
        }
    }

    if (!isClosable) {
        content()
        return
    }

    val dismissState = rememberSwipeToDismissBoxState(
        confirmValueChange = { value ->
            if (value == SwipeToDismissBoxValue.EndToStart) onRequestClose()
            false
        },
        positionalThreshold = { it * 0.45f },
    )
    SwipeToDismissBox(
        state = dismissState,
        enableDismissFromStartToEnd = false,
        enableDismissFromEndToStart = true,
        backgroundContent = {
            Box(
                modifier = Modifier.fillMaxSize().background(colors.danger).padding(horizontal = 16.dp),
                contentAlignment = Alignment.CenterEnd,
            ) {
                Text(
                    text = stringResource(R.string.b21_a14_close_tab),
                    fontSize = 13.sp,
                    fontWeight = FontWeight.SemiBold,
                    color = colors.onPrimary,
                )
            }
        },
        content = { content() },
    )
}
