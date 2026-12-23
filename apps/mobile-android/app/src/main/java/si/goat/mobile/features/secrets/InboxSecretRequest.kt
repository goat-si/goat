package si.goat.mobile.features.secrets

import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import si.goat.mobile.designsystem.components.GoatInboxActionPill
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.inbox.InboxQueueItem
import si.goat.mobile.features.inbox.openInboxThread
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.LocalGoatNavigator

/**
 * A secret request in the Inbox. It is answered in its thread only, where the route and the address are checked and the screen is
 * protected. Declining needs none of that.
 */
@Composable
internal fun InboxSecretRequest(item: InboxQueueItem, canDecline: Boolean, declineLabel: String, onDecline: () -> Unit) {
    val text = rememberSecretVaultText()
    val colors = GoatTheme.colors
    val navigator = LocalGoatNavigator.current
    val environmentId = item.environmentId.orEmpty()
    Text(item.title, style = MaterialTheme.typography.titleMedium, color = colors.foreground)
    item.detail?.let { Text(it, style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted) }
    Text(text.inboxNote, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
    GoatInboxActionPill(
        text.openInThread,
        primary = true,
        enabled = navigator.canOpen(GoatRouteName.Thread) && environmentId.isNotBlank() && item.threadId.isNotBlank(),
        modifier = Modifier.fillMaxWidth(),
    ) { navigator.openInboxThread(environmentId, item.threadId) }
    GoatInboxActionPill(declineLabel, primary = false, enabled = canDecline, onClick = onDecline)
}
