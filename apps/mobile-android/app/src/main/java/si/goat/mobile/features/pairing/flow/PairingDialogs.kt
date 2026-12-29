package si.goat.mobile.features.pairing.flow

import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.res.stringResource
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.l10n.appCopy

/** The RN `Dialog.alert` / `Dialog.confirm` calls of the pairing page, as Material alert dialogs (Dialog.android.tsx). */
@Composable
internal fun PairingDialogs(
    dialog: PairingDialog?,
    onDismiss: () -> Unit,
    onConfirmRemoveOldHub: (Boolean) -> Unit,
    onOpenSettings: () -> Unit,
    onConfirmCancelPairing: () -> Unit,
    onConfirmNewKeys: (Boolean) -> Unit = {},
) {
    val tr = appCopy()
    when (dialog) {
        null -> Unit
        is PairingDialog.RemoveOldHub -> PairingAlert(
            title = tr("Remove ${dialog.hubLabel}?"),
            message = listOfNotNull(stringResource(R.string.b33_pair_remove_body, dialog.hubLabel), dialog.notice?.let(tr)).joinToString("\n\n"),
            dismissLabel = tr("Keep ${dialog.hubLabel}"),
            onDismiss = { onConfirmRemoveOldHub(false) },
            confirmLabel = stringResource(R.string.action_remove),
            destructive = true,
            onConfirm = { onConfirmRemoveOldHub(true) },
        )
        is PairingDialog.ConfirmedMachineChanged -> PairingAlert(
            title = stringResource(R.string.b27_pair_new_keys_title, dialog.machine),
            message = stringResource(R.string.b27_pair_new_keys_body),
            dismissLabel = stringResource(R.string.b27_pair_new_keys_keep),
            onDismiss = { onConfirmNewKeys(false) },
            confirmLabel = stringResource(R.string.b27_pair_new_keys_replace),
            destructive = true,
            onConfirm = { onConfirmNewKeys(true) },
        )
        is PairingDialog.ClientNotSupported -> PairingAlert(
            title = stringResource(R.string.threads_empty_unsupported_title),
            message = tr(dialog.message),
            dismissLabel = null,
            onDismiss = onDismiss,
            confirmLabel = stringResource(R.string.action_ok),
            onConfirm = onDismiss,
        )
        PairingDialog.CameraAccessNeeded -> PairingAlert(
            title = stringResource(R.string.a8_composer_camera_access_needed_title),
            message = stringResource(R.string.a8_composer_camera_denied_message),
            dismissLabel = stringResource(R.string.action_cancel),
            onDismiss = onDismiss,
            confirmLabel = stringResource(R.string.a8_composer_open_settings),
            onConfirm = onOpenSettings,
        )
        is PairingDialog.CancelPairing -> PairingAlert(
            title = tr("Cancel pairing?"),
            message = if (dialog.inCodeOrChecking) {
                tr("Leaving now will cancel this verification code. You will need a new QR code from GOAT Desktop to pair.")
            } else {
                tr("Leaving now will cancel this pairing attempt.")
            },
            dismissLabel = tr("Keep waiting"),
            onDismiss = onDismiss,
            confirmLabel = stringResource(R.string.pairing_cancel),
            destructive = true,
            onConfirm = onConfirmCancelPairing,
        )
    }
}

@Composable
private fun PairingAlert(
    title: String,
    message: String,
    dismissLabel: String?,
    onDismiss: () -> Unit,
    confirmLabel: String,
    onConfirm: () -> Unit,
    destructive: Boolean = false,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(title, style = PairingText.title, color = colors.foreground) },
        text = { Text(message, style = PairingText.sm, color = colors.foregroundMuted) },
        containerColor = colors.card,
        confirmButton = {
            TextButton(onClick = onConfirm) {
                Text(tr(confirmLabel), style = PairingText.smMedium, color = if (destructive) colors.danger else colors.foreground)
            }
        },
        dismissButton = dismissLabel?.let { label ->
            {
                TextButton(onClick = onDismiss) {
                    Text(tr(label), style = PairingText.smMedium, color = colors.foreground)
                }
            }
        },
    )
}
