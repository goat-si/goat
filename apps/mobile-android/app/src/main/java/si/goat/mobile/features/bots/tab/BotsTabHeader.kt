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
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.Search
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.fleet.CompactMachinePill
import si.goat.mobile.designsystem.components.fleet.MachinePill
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.navigation.WorkspaceHeaderIconButton

/** The computers as a dot and a count, or the chosen one by name. Without a computer it is the button that pairs one. */
@Composable
fun BotsTabHeaderTitle(
    machineName: String?, online: Int, total: Int, needsYou: Int, active: Boolean, machineOnline: Boolean = online > 0, onClick: (() -> Unit)?,
) {
    if (total == 0) MachinePill(machineName, online, total, needsYou, active, onClick = onClick)
    else CompactMachinePill(machineName, machineOnline, online, total, needsYou, active, onClick)
}

/** Search, Connect apps and New bot, 48dp each. Search and Connect apps need a computer, so without one only New bot is left. */
@Composable
fun BotsTabHeaderTrailing(
    searchOpen: Boolean = false, onSearch: (() -> Unit)? = null, showReauthDot: Boolean = false, onConnectApps: (() -> Unit)? = null, onClick: () -> Unit,
) {
    Row(verticalAlignment = Alignment.CenterVertically) {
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
        WorkspaceHeaderIconButton(imageVector = Icons.Outlined.Add, contentDescription = stringResource(R.string.bot_roster_new), onClick = onClick)
    }
}

/** An app waits for a sign-in. The ring keeps the dot apart from the button under it. */
@Composable
private fun ReauthDot(modifier: Modifier = Modifier) {
    val colors = GoatTheme.colors
    Box(modifier.size(10.dp).background(colors.attention, CircleShape).border(1.5.dp, colors.screen, CircleShape))
}
