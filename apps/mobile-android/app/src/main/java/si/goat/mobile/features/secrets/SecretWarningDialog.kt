package si.goat.mobile.features.secrets

import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.res.stringResource
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatTheme

/** Asks before text with an API key or a token in it is sent. */
@Composable
internal fun SecretWarningDialog(onHide: () -> Unit, onSend: () -> Unit, onCancel: () -> Unit) {
    val colors = GoatTheme.colors
    AlertDialog(
        onDismissRequest = onCancel,
        containerColor = colors.card,
        titleContentColor = colors.foreground,
        textContentColor = colors.foreground,
        title = { Text(stringResource(R.string.secret_warning_title)) },
        text = { Text(stringResource(R.string.secret_warning_detail)) },
        dismissButton = { TextButton(onClick = onCancel) { Text(stringResource(R.string.action_cancel)) } },
        confirmButton = {
            TextButton(onClick = onSend) { Text(stringResource(R.string.secret_warning_send), color = colors.danger) }
            TextButton(onClick = onHide) { Text(stringResource(R.string.secret_warning_hide)) }
        },
    )
}
