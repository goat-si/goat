package si.goat.mobile.features.settings.notifications

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import si.goat.mobile.R
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.auth.NotificationPrivacyMode
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.storage.SharedPreferencesAppPreferencesStore
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/** Tells a phone that had the app before that its alerts now show their content, once, with the way back. */
@Composable
internal fun PreviewNoticeHost(client: GoatCoreClient, store: SharedPreferencesAppPreferencesStore, modifier: Modifier = Modifier) {
    val hidesByOldDefault by store.hidesByOldDefault.collectAsStateWithLifecycle()
    LaunchedEffect(client, hidesByOldDefault) {
        // A client that is still starting refuses, so this waits for its next change.
        if (hidesByOldDefault) client.workspace.first { client.setNotificationPrivacy(NotificationPrivacyMode.FULL) == CoreActionResult.Accepted }
    }
    val pending by store.previewNotice.collectAsStateWithLifecycle()
    if (!pending) return
    val scope = rememberCoroutineScope()
    PreviewNotice(
        onHide = {
            scope.launch {
                // A client that is still starting refuses. The notice stays then.
                if (client.setNotificationPrivacy(NotificationPrivacyMode.SAFE_GENERIC) == CoreActionResult.Accepted) store.previewNoticeAnswered()
            }
        },
        onKeep = store::previewNoticeAnswered,
        modifier = modifier,
    )
}

@Composable
internal fun PreviewNotice(onHide: () -> Unit, onKeep: () -> Unit, modifier: Modifier = Modifier) {
    val colors = GoatTheme.colors
    Surface(
        modifier = modifier.statusBarsPadding().padding(horizontal = 12.dp, vertical = 8.dp).fillMaxWidth(),
        shape = RoundedCornerShape(GoatRadius.InsetSection),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
    ) {
        Column(Modifier.padding(horizontal = 12.dp, vertical = 10.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(
                stringResource(R.string.phone_alert_preview_notice),
                Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                style = MaterialTheme.typography.titleSmall,
                color = colors.foreground,
            )
            Row(Modifier.align(Alignment.End), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                OutlinedButton(onClick = onHide, modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget)) {
                    Text(stringResource(R.string.phone_alert_preview_notice_hide), color = colors.foreground)
                }
                Button(
                    onClick = onKeep,
                    colors = ButtonDefaults.buttonColors(containerColor = colors.primary, contentColor = colors.onPrimary),
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                ) { Text(stringResource(R.string.action_ok)) }
            }
        }
    }
}
