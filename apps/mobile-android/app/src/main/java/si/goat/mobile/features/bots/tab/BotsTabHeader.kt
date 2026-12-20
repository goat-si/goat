package si.goat.mobile.features.bots.tab

import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Add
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

/** RN features/workspace/BotsTabScreen.tsx:775-778. */
@Composable
fun BotsTabHeaderTrailing(onClick: () -> Unit) {
    WorkspaceHeaderIconButton(imageVector = Icons.Outlined.Add, contentDescription = stringResource(R.string.bot_roster_new), onClick = onClick)
}
