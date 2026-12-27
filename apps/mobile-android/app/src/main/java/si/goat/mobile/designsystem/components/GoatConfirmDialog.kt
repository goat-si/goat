package si.goat.mobile.designsystem.components

import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.text.font.FontWeight
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/**
 * Asks once before an action that cannot be taken back (removing a queued message, stopping a thread, closing a tab on
 * the computer). The confirm button names the action, in the danger color unless [isDanger] is off; dismissing the dialog does nothing.
 */
@Composable
internal fun GoatConfirmDialog(
    title: String,
    message: String?,
    confirmLabel: String,
    dismissLabel: String,
    onConfirm: () -> Unit,
    onDismiss: () -> Unit,
    isDanger: Boolean = true,
) {
    val colors = GoatTheme.colors
    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = colors.card,
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        title = { Text(title, style = MaterialTheme.typography.titleMedium, color = colors.foreground) },
        text = message?.let { { Text(it, style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted) } },
        confirmButton = {
            TextButton(onClick = onConfirm) {
                Text(confirmLabel, style = MaterialTheme.typography.labelLarge.copy(fontWeight = FontWeight.SemiBold), color = if (isDanger) colors.danger else colors.foreground)
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) {
                Text(dismissLabel, style = MaterialTheme.typography.labelLarge, color = colors.foreground)
            }
        },
    )
}
