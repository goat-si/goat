package si.goat.mobile.features.devtools.files

import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.KeyboardArrowUp
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/** What the menu of an open text file can do besides copying it. */
internal class FilePreviewTools(
    /** Null when the file cannot be edited here. */
    val onEdit: (() -> Unit)?,
    val onFind: () -> Unit,
    val onGoToLine: () -> Unit,
    val find: FileFindState? = null,
)

/** Find in the open file. It stays above the text, which scrolls to the match. */
@Composable
internal fun FileFindBar(
    find: FileFindState,
    onQuery: (String) -> Unit,
    onMove: (Int) -> Unit,
    onClose: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val focus = remember { FocusRequester() }
    LaunchedEffect(Unit) { runCatching { focus.requestFocus() } }
    Row(modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 4.dp), verticalAlignment = Alignment.CenterVertically) {
        OutlinedTextField(
            value = find.query,
            onValueChange = onQuery,
            singleLine = true,
            placeholder = { Text(stringResource(R.string.b25_files_find), color = colors.foregroundMuted) },
            trailingIcon = if (find.query.isEmpty()) {
                null
            } else {
                {
                    val count = when {
                        find.matches.isEmpty() -> stringResource(R.string.b25_files_no_matches)
                        find.limited -> "${find.current + 1}/${find.matches.size}+"
                        else -> "${find.current + 1}/${find.matches.size}"
                    }
                    Text(
                        text = count,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                        modifier = Modifier.padding(horizontal = 12.dp).semantics { liveRegion = LiveRegionMode.Polite },
                    )
                }
            },
            keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
            keyboardActions = KeyboardActions(onSearch = { onMove(1) }),
            modifier = Modifier.weight(1f).focusRequester(focus),
        )
        FindButton(Icons.Rounded.KeyboardArrowUp, stringResource(R.string.b25_files_previous_match), find.matches.isNotEmpty()) { onMove(-1) }
        FindButton(Icons.Rounded.KeyboardArrowDown, stringResource(R.string.b25_files_next_match), find.matches.isNotEmpty()) { onMove(1) }
        FindButton(Icons.Rounded.Close, stringResource(R.string.b25_files_close_find), enabled = true, onClick = onClose)
    }
}

@Composable
private fun FindButton(icon: ImageVector, label: String, enabled: Boolean, onClick: () -> Unit) {
    val colors = GoatTheme.colors
    IconButton(onClick = onClick, enabled = enabled) {
        Icon(icon, contentDescription = label, tint = if (enabled) colors.foreground else colors.foregroundTertiary)
    }
}

@Composable
internal fun GoToLineDialog(onGo: (Int) -> Unit, onDismiss: () -> Unit) {
    val colors = GoatTheme.colors
    var typed by remember { mutableStateOf("") }
    val line = typed.toIntOrNull()?.takeIf { it >= 1 }
    fun go() = line?.let(onGo)
    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = colors.card,
        title = { Text(stringResource(R.string.b25_files_go_to_line), style = MaterialTheme.typography.titleMedium, color = colors.foreground) },
        text = {
            OutlinedTextField(
                value = typed,
                onValueChange = { text -> typed = text.filter(Char::isDigit).take(9) },
                singleLine = true,
                label = { Text(stringResource(R.string.b25_files_line_number)) },
                textStyle = GoatTokens.MonoStyle.copy(color = colors.foreground),
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number, imeAction = ImeAction.Go),
                keyboardActions = KeyboardActions(onGo = { go() }),
            )
        },
        confirmButton = {
            TextButton(onClick = { go() }, enabled = line != null) {
                Text(stringResource(R.string.b25_go), color = if (line != null) colors.foreground else colors.foregroundTertiary)
            }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.bot_roster_cancel), color = colors.foregroundMuted) } },
    )
}
