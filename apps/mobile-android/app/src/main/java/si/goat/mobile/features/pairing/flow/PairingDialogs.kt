package si.goat.mobile.features.pairing.flow

import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import si.goat.mobile.designsystem.theme.GoatTheme

/** The RN `Dialog.alert` / `Dialog.confirm` calls of the pairing page, as Material alert dialogs (Dialog.android.tsx). */
@Composable
internal fun PairingDialogs(
    dialog: PairingDialog?,
    onDismiss: () -> Unit,
    onConfirmRemoveOldHub: (Boolean) -> Unit,
    onOpenSettings: () -> Unit,
    onConfirmCancelPairing: () -> Unit,
) {
    when (dialog) {
        null -> Unit
        is PairingDialog.RemoveOldHub -> PairingAlert(
            title = "Remove ${dialog.hubLabel}?",
            message = "The new hub is connected. ${dialog.notice}",
            dismissLabel = "Keep ${dialog.hubLabel}",
            onDismiss = { onConfirmRemoveOldHub(false) },
            confirmLabel = "Remove",
            destructive = true,
            onConfirm = { onConfirmRemoveOldHub(true) },
        )
        is PairingDialog.ClientNotSupported -> PairingAlert(
            title = "Client not supported",
            message = dialog.message,
            dismissLabel = null,
            onDismiss = onDismiss,
            confirmLabel = "OK",
            onConfirm = onDismiss,
        )
        PairingDialog.CameraAccessNeeded -> PairingAlert(
            title = "Camera access needed",
            message = "Camera access was denied for this app. Open Settings to enable it.",
            dismissLabel = "Cancel",
            onDismiss = onDismiss,
            confirmLabel = "Open Settings",
            onConfirm = onOpenSettings,
        )
        is PairingDialog.CancelPairing -> PairingAlert(
            title = "Cancel pairing?",
            message = if (dialog.inCodeOrChecking) {
                "Leaving now will cancel this verification code. You will need a new QR code from GOAT Desktop to pair."
            } else {
                "Leaving now will cancel this pairing attempt."
            },
            dismissLabel = "Keep waiting",
            onDismiss = onDismiss,
            confirmLabel = "Cancel pairing",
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
    val colors = GoatTheme.colors
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(title, style = PairingText.title, color = colors.foreground) },
        text = { Text(message, style = PairingText.sm, color = colors.foregroundMuted) },
        containerColor = colors.card,
        confirmButton = {
            TextButton(onClick = onConfirm) {
                Text(confirmLabel, style = PairingText.smMedium, color = if (destructive) colors.danger else colors.foreground)
            }
        },
        dismissButton = dismissLabel?.let { label ->
            {
                TextButton(onClick = onDismiss) {
                    Text(label, style = PairingText.smMedium, color = colors.foreground)
                }
            }
        },
    )
}
