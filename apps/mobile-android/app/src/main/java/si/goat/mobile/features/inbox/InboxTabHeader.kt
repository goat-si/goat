package si.goat.mobile.features.inbox

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Schedule
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.R
import si.goat.mobile.navigation.WorkspaceHeaderIconButton
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName

/** RN features/workspace/InboxTabScreen.tsx:366-382. */
@Composable
fun InboxTabHeaderTitle(count: Int) {
    val colors = GoatTheme.colors
    val pending = stringResource(R.string.inbox_queue_pending, count)
    Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
        Text(stringResource(R.string.tab_inbox), style = MaterialTheme.typography.titleLarge, color = colors.foreground)
        if (count > 0) Text(count.toString(), style = MaterialTheme.typography.labelMedium, color = colors.onPrimary,
            modifier = Modifier.clip(CircleShape).background(colors.primary).defaultMinSize(minWidth = 22.dp)
                .semantics { contentDescription = pending }.padding(horizontal = 6.dp, vertical = 2.dp))
    }
}

/** RN features/workspace/InboxTabScreen.tsx:383-389. */
@Composable
fun InboxTabHeaderTrailing(onOpenDecisionHistory: () -> Unit) {
    WorkspaceHeaderIconButton(Icons.Outlined.Schedule, stringResource(R.string.inbox_queue_history), onOpenDecisionHistory)
}

/** RN InboxTabScreen.tsx:383-389 opens SettingsDecisionInbox. */
@Composable
fun InboxHistoryHeader(navigator: GoatNavigator) {
    if (navigator.canOpen(GoatRouteName.Settings) && navigator.canOpen(GoatRouteName.SettingsDecisionInbox)) {
        InboxTabHeaderTrailing {
            navigator.openSettings(requireNotNull(GoatRoute.settingsPageRoute(GoatRouteName.SettingsDecisionInbox)))
        }
    }
}
