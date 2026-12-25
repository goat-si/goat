package si.goat.mobile.designsystem.components

import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.res.stringResource
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/**
 * Asks before a form closes with words the person typed. Every way out goes through it: the close button and Back call
 * [close], and a sheet that can be dragged or tapped away asks [holds]. A form that saved closes without it.
 */
@Stable
internal class GoatDiscardGuard(private val isDirty: () -> Boolean, private val onClose: () -> Unit) {
    var isAsking by mutableStateOf(false)
        private set

    /** Closes a form with nothing to lose, and asks about any other. */
    fun close() {
        if (!holds()) onClose()
    }

    /** True when the form has to stay because the person is asked first. */
    fun holds(): Boolean = isDirty().also { if (it) isAsking = true }

    fun keepEditing() {
        isAsking = false
    }

    fun discard() {
        isAsking = false
        onClose()
    }
}

/** Show a [GoatDiscardDialog] for it next to the form. */
@Composable
internal fun rememberDiscardGuard(isDirty: Boolean, onClose: () -> Unit): GoatDiscardGuard {
    val dirty by rememberUpdatedState(isDirty)
    val close by rememberUpdatedState(onClose)
    return remember { GoatDiscardGuard({ dirty }, { close() }) }
}

@Composable
internal fun GoatDiscardDialog(guard: GoatDiscardGuard) {
    if (!guard.isAsking) return
    val colors = GoatTheme.colors
    AlertDialog(
        onDismissRequest = guard::keepEditing,
        containerColor = colors.card,
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        title = { Text(stringResource(R.string.b33_l6_discard_title), style = MaterialTheme.typography.titleMedium, color = colors.foreground) },
        text = { Text(stringResource(R.string.b33_l6_discard_message), style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted) },
        confirmButton = {
            TextButton(onClick = guard::discard) {
                Text(stringResource(R.string.b33_l6_discard), style = MaterialTheme.typography.labelLarge, color = colors.danger)
            }
        },
        dismissButton = {
            TextButton(onClick = guard::keepEditing) {
                Text(stringResource(R.string.b33_l6_discard_keep), style = MaterialTheme.typography.labelLarge, color = colors.foreground)
            }
        },
    )
}
