package si.goat.mobile.features.adaptive

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ViewSidebar
import androidx.compose.material.icons.outlined.QrCodeScanner
import androidx.compose.material3.ExtendedFloatingActionButton
import androidx.compose.material3.FloatingActionButtonDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatTheme

/** Which list the empty detail sits beside (RN WorkspaceEmptyDetail tab prop). */
enum class EmptyDetailKind { BOTS, THREADS, SETTINGS, PULL_REQUESTS }

/**
 * RN WorkspaceEmptyDetail (features/layout/WorkspaceEmptyDetail.tsx:12-78) on Android. Without a paired hub it
 * says "Connect your hub" with "Scan QR code" (HomeRouteScreen.tsx:303-306); the button needs [onAddConnection],
 * which is null while the pairing screen is not registered. Otherwise it names what to pick in the list; "New
 * thread" shows only when [onStartNewTask] is non-null, which the caller leaves null while the list is visible
 * (HomeRouteScreen.tsx:307-309).
 */
@Composable
fun WorkspaceEmptyDetail(
    kind: EmptyDetailKind,
    hubConnected: Boolean,
    onAddConnection: (() -> Unit)?,
    onStartNewTask: (() -> Unit)?,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    Box(
        modifier.fillMaxSize().background(colors.screen).padding(horizontal = 40.dp),
        contentAlignment = Alignment.Center,
    ) {
        if (!hubConnected) {
            Column(
                Modifier.widthIn(max = 430.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text(
                    text = stringResource(R.string.adaptive_connect_hub_title),
                    style = MaterialTheme.typography.titleLarge,
                    fontWeight = FontWeight.SemiBold,
                    color = colors.foreground,
                    textAlign = TextAlign.Center,
                )
                Text(
                    text = stringResource(R.string.adaptive_connect_hub_detail),
                    style = MaterialTheme.typography.bodyLarge,
                    color = colors.foregroundMuted,
                    textAlign = TextAlign.Center,
                )
                if (onAddConnection != null) {
                    Spacer(Modifier.height(12.dp))
                    // The content-slot form: its label merges into the button for TalkBack (the text/icon form's does not).
                    ExtendedFloatingActionButton(
                        onClick = onAddConnection,
                        containerColor = colors.primary,
                        contentColor = colors.onPrimary,
                        elevation = FloatingActionButtonDefaults.elevation(0.dp, 0.dp, 0.dp, 0.dp),
                    ) {
                        Icon(Icons.Outlined.QrCodeScanner, contentDescription = null)
                        Spacer(Modifier.width(12.dp))
                        Text(stringResource(R.string.adaptive_scan_qr_code))
                    }
                }
            }
        } else {
            Column(
                Modifier.widthIn(max = 360.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Icon(
                    Icons.AutoMirrored.Outlined.ViewSidebar,
                    contentDescription = null,
                    modifier = Modifier.size(34.dp),
                    tint = colors.foregroundTertiary,
                )
                Text(
                    text = stringResource(
                        when (kind) {
                            EmptyDetailKind.BOTS -> R.string.adaptive_empty_bot_title
                            EmptyDetailKind.THREADS -> R.string.adaptive_empty_thread_title
                            EmptyDetailKind.SETTINGS -> R.string.adaptive_empty_setting_title
                            EmptyDetailKind.PULL_REQUESTS -> R.string.adaptive_empty_pull_request_title
                        },
                    ),
                    style = MaterialTheme.typography.titleLarge,
                    fontWeight = FontWeight.SemiBold,
                    color = colors.foreground,
                    textAlign = TextAlign.Center,
                )
                Text(
                    text = stringResource(
                        when (kind) {
                            EmptyDetailKind.BOTS -> R.string.adaptive_empty_bot_detail
                            EmptyDetailKind.THREADS -> R.string.adaptive_empty_thread_detail
                            EmptyDetailKind.SETTINGS -> R.string.adaptive_empty_setting_detail
                            EmptyDetailKind.PULL_REQUESTS -> R.string.adaptive_empty_pull_request_detail
                        },
                    ),
                    style = MaterialTheme.typography.bodyLarge,
                    color = colors.foregroundMuted,
                    textAlign = TextAlign.Center,
                )
                if (onStartNewTask != null && kind == EmptyDetailKind.THREADS) {
                    ExtendedFloatingActionButton(
                        onClick = onStartNewTask,
                        containerColor = colors.primary,
                        contentColor = colors.onPrimary,
                        shape = RoundedCornerShape(16.dp),
                        elevation = FloatingActionButtonDefaults.elevation(0.dp, 0.dp, 0.dp, 0.dp),
                        modifier = Modifier.padding(top = 8.dp),
                    ) {
                        Icon(painterResource(R.drawable.ic_goat_new_thread), contentDescription = null, modifier = Modifier.size(20.dp))
                        Spacer(Modifier.width(12.dp))
                        Text(stringResource(R.string.action_new_thread))
                    }
                }
            }
        }
    }
}
