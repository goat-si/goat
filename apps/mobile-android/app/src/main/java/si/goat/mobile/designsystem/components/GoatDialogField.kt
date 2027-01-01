package si.goat.mobile.designsystem.components

import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.LocalTextStyle
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.TextFieldValue
import kotlinx.coroutines.flow.first
import si.goat.mobile.designsystem.theme.GoatTheme

/**
 * The field of a dialog that asks for one thing. It has the cursor when the dialog opens, after the words that are there, and the
 * keyboard's Done does what the confirm button does.
 */
@Composable
internal fun GoatDialogField(
    value: String,
    onValueChange: (String) -> Unit,
    onDone: () -> Unit,
    label: String? = null,
    placeholder: String? = null,
    accessibilityLabel: String? = placeholder,
    enabled: Boolean = true,
    isError: Boolean = false,
    keyboardType: KeyboardType = KeyboardType.Text,
    textStyle: TextStyle = LocalTextStyle.current,
) {
    val colors = GoatTheme.colors
    val window = LocalWindowInfo.current
    val focus = remember { FocusRequester() }
    var field by remember { mutableStateOf(TextFieldValue(value, TextRange(value.length))) }
    // The caller may have shortened or refused what was typed.
    val shown = if (field.text == value) field else TextFieldValue(value, TextRange(field.selection.end.coerceAtMost(value.length)))
    LaunchedEffect(focus) {
        // The keyboard does not open for a window that has no focus yet.
        snapshotFlow { window.isWindowFocused }.first { it }
        focus.requestFocusSafely()
    }
    OutlinedTextField(
        value = shown,
        onValueChange = {
            field = it
            if (it.text != value) onValueChange(it.text)
        },
        modifier = Modifier.fillMaxWidth().focusRequester(focus)
            .semantics { if (label == null && accessibilityLabel != null) contentDescription = accessibilityLabel },
        enabled = enabled,
        textStyle = textStyle,
        label = label?.let { { Text(it) } },
        placeholder = placeholder?.let { { Text(it, color = colors.foregroundTertiary) } },
        isError = isError,
        keyboardOptions = KeyboardOptions(keyboardType = keyboardType, imeAction = ImeAction.Done),
        keyboardActions = KeyboardActions(onDone = { onDone() }),
        singleLine = true,
        colors = OutlinedTextFieldDefaults.colors(
            focusedBorderColor = colors.focus,
            unfocusedBorderColor = colors.border,
            errorBorderColor = colors.danger,
            focusedTextColor = colors.foreground,
            unfocusedTextColor = colors.foreground,
        ),
    )
}
