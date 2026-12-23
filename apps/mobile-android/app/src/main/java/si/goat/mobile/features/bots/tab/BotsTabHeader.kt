package si.goat.mobile.features.bots.tab

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Add
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.Search
import androidx.compose.ui.Alignment
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import androidx.compose.ui.res.stringResource
import androidx.compose.runtime.Composable
import si.goat.mobile.designsystem.components.fleet.MachinePill
import si.goat.mobile.navigation.WorkspaceHeaderIconButton

/** RN features/workspace/BotsTabScreen.tsx:763-774. */
@Composable
fun BotsTabHeaderTitle(machineName: String?, online: Int, total: Int, needsYou: Int, active: Boolean, onClick: (() -> Unit)?) {
    MachinePill(machineName, online, total, needsYou, active, onClick = onClick)
}

/** RN features/workspace/BotsTabScreen.tsx:775-778, with the search of the Threads header in front. */
@Composable
fun BotsTabHeaderTrailing(isSearchOpen: Boolean = false, onToggleSearch: (() -> Unit)? = null, onNewBot: () -> Unit) {
    Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
        if (onToggleSearch != null) WorkspaceHeaderIconButton(
            imageVector = if (isSearchOpen) Icons.Rounded.Close else Icons.Rounded.Search,
            contentDescription = stringResource(if (isSearchOpen) R.string.threads_cancel_search else R.string.b25_bots_search),
            onClick = onToggleSearch,
        )
        WorkspaceHeaderIconButton(imageVector = Icons.Outlined.Add, contentDescription = stringResource(R.string.bot_roster_new), onClick = onNewBot)
    }
}
