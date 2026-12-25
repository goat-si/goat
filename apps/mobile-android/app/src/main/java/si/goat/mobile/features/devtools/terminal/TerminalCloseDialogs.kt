package si.goat.mobile.features.devtools.terminal

import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.res.stringResource
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.devtools.TerminalStatus

/** The program is over, so closing takes nothing away but its history. */
internal val TerminalStatus.hasEnded: Boolean
    get() = this == TerminalStatus.EXITED || this == TerminalStatus.CLOSED || this == TerminalStatus.ERROR

/** Asks before a running terminal is closed, in the list and on the terminal's own screen. */
@Composable
internal fun TerminalCloseDialog(name: String, onConfirm: () -> Unit, onDismiss: () -> Unit) = CloseDialog(
    title = stringResource(R.string.b26_terminal_close_title, name),
    body = stringResource(R.string.b26_terminal_close_body),
    onConfirm = onConfirm,
    onDismiss = onDismiss,
)

/** Asks once for all terminals that ended. [machines] names their computers when there are several. */
@Composable
internal fun ExitedTerminalsCloseDialog(count: Int, machines: List<String>, onConfirm: () -> Unit, onDismiss: () -> Unit) = CloseDialog(
    title = stringResource(R.string.b26_terminal_close_exited_title, count),
    body = if (machines.size > 1) {
        stringResource(R.string.b26_terminal_close_exited_body_machines, machines.joinToString(", "))
    } else {
        stringResource(R.string.b26_terminal_close_exited_body)
    },
    onConfirm = onConfirm,
    onDismiss = onDismiss,
)

@Composable
private fun CloseDialog(title: String, body: String, onConfirm: () -> Unit, onDismiss: () -> Unit) {
    val colors = GoatTheme.colors
    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = colors.card,
        title = { Text(title, color = colors.foreground) },
        text = { Text(body, color = colors.foregroundMuted) },
        confirmButton = { TextButton(onClick = onConfirm) { Text(stringResource(R.string.action_close), color = colors.danger) } },
        dismissButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.bot_roster_cancel), color = colors.foreground) } },
    )
}

/** Asks before the shell of a terminal is replaced. */
@Composable
internal fun TerminalRestartDialog(onConfirm: () -> Unit, onDismiss: () -> Unit) {
    val colors = GoatTheme.colors
    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = colors.card,
        title = { Text(stringResource(R.string.b25_a4_restart_title), color = colors.foreground) },
        text = { Text(stringResource(R.string.b25_a4_restart_body), color = colors.foregroundMuted) },
        confirmButton = { TextButton(onClick = onConfirm) { Text(stringResource(R.string.b25_a4_restart), color = colors.danger) } },
        dismissButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.bot_roster_cancel), color = colors.foreground) } },
    )
}
