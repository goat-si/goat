package si.goat.mobile.features.bots.tab

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Add
import androidx.compose.material.icons.outlined.Extension
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.MoreHoriz
import androidx.compose.material.icons.rounded.Search
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatMenu
import si.goat.mobile.designsystem.components.GoatMenuAction
import si.goat.mobile.designsystem.components.fleet.CompactMachinePill
import si.goat.mobile.designsystem.components.fleet.MachinePill
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.adaptive.LocalAdaptiveDetailState
import si.goat.mobile.navigation.WorkspaceHeaderIconButton

/** The computers as a dot and a count, or the chosen one by name. Without a computer it is the button that pairs one. */
@Composable
fun BotsTabHeaderTitle(
    machineName: String?, online: Int, total: Int, needsYou: Int, active: Boolean, machineOnline: Boolean = online > 0, onClick: (() -> Unit)?,
) {
    if (total == 0) MachinePill(machineName, online, total, needsYou, active, onClick = onClick)
    else CompactMachinePill(machineName, machineOnline, online, total, needsYou, active, onClick)
}

/**
 * Search, Connect apps and New bot, 48dp each. In a narrow split sidebar (< 315dp, e.g. unfolded Galaxy Fold),
 * Search and Connect apps fold into one More menu so the centered machine pill never gets crushed.
 */
@Composable
fun BotsTabHeaderTrailing(
    searchOpen: Boolean = false, onSearch: (() -> Unit)? = null, showReauthDot: Boolean = false, onConnectApps: (() -> Unit)? = null, onClick: () -> Unit,
) {
    val narrowSidebar = LocalAdaptiveDetailState.current?.let { it.usesSplitView && it.listPaneWidth in 1f..315f } == true
    val foldSecondary = narrowSidebar && !searchOpen && onSearch != null && onConnectApps != null
    Row(verticalAlignment = Alignment.CenterVertically) {
        if (foldSecondary) {
            var menuOpen by remember { mutableStateOf(false) }
            val searchLabel = stringResource(R.string.b25_bots_search)
            val connectLabel = stringResource(if (showReauthDot) R.string.connect_apps_entry_attention else R.string.connect_apps_title)
            Box {
                WorkspaceHeaderIconButton(
                    imageVector = Icons.Rounded.MoreHoriz,
                    contentDescription = stringResource(R.string.b34_more_actions),
                    onClick = { menuOpen = true },
                )
                if (showReauthDot) ReauthDot(Modifier.align(Alignment.TopEnd).offset(x = (-7).dp, y = 7.dp))
                GoatMenu(
                    expanded = menuOpen,
                    onDismissRequest = { menuOpen = false },
                    items = listOf(
                        GoatMenuAction(
                            id = "bots-search",
                            title = searchLabel,
                            icon = Icons.Rounded.Search,
                            onClick = { onSearch() },
                        ),
                        GoatMenuAction(
                            id = "bots-connect-apps",
                            title = connectLabel,
                            icon = Icons.Outlined.Extension,
                            onClick = { onConnectApps() },
                        ),
                    ),
                )
            }
        } else {
            if (onSearch != null) {
                WorkspaceHeaderIconButton(
                    imageVector = if (searchOpen) Icons.Rounded.Close else Icons.Rounded.Search,
                    contentDescription = stringResource(if (searchOpen) R.string.threads_cancel_search else R.string.b25_bots_search), onClick = onSearch,
                )
            }
            if (onConnectApps != null) {
                Box {
                    WorkspaceHeaderIconButton(
                        iconRes = R.drawable.ic_goat_plug,
                        contentDescription = stringResource(if (showReauthDot) R.string.connect_apps_entry_attention else R.string.connect_apps_title), onClick = onConnectApps,
                    )
                    if (showReauthDot) ReauthDot(Modifier.align(Alignment.TopEnd).offset(x = (-7).dp, y = 7.dp))
                }
            }
        }
        WorkspaceHeaderIconButton(imageVector = Icons.Outlined.Add, contentDescription = stringResource(R.string.bot_roster_new), onClick = onClick)
    }
}

/** An app waits for a sign-in. The ring keeps the dot apart from the button under it. */
@Composable
private fun ReauthDot(modifier: Modifier = Modifier) {
    val colors = GoatTheme.colors
    Box(modifier.size(10.dp).background(colors.attention, CircleShape).border(1.5.dp, colors.screen, CircleShape))
}
