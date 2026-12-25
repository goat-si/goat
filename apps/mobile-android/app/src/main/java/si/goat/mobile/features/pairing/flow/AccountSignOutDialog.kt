package si.goat.mobile.features.pairing.flow

import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.res.stringResource
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatTheme

/**
 * Asked wherever this phone signs out of its account. Signing out removes the computers that the account added, and their unsent work
 * (LiveCloudAuthAndQrController.signOutAccount), so one tap must not be enough.
 */
@Composable
internal fun AccountSignOutDialog(onDismiss: () -> Unit, onSignOut: () -> Unit) {
    val colors = GoatTheme.colors
    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = colors.card,
        title = { Text(stringResource(R.string.b33_sign_out_title), style = PairingText.title, color = colors.foreground) },
        text = { Text(stringResource(R.string.b33_sign_out_body), style = PairingText.sm, color = colors.foregroundMuted) },
        confirmButton = {
            TextButton(onClick = { onDismiss(); onSignOut() }) {
                Text(stringResource(R.string.b33_sign_out_confirm), style = PairingText.smMedium, color = colors.danger)
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) { Text(stringResource(R.string.action_cancel), style = PairingText.smMedium, color = colors.foreground) }
        },
    )
}
