package si.goat.mobile.features.threads.composer

import android.net.Uri
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.content.MediaType
import androidx.compose.foundation.content.ReceiveContentListener
import androidx.compose.foundation.content.TransferableContent
import androidx.compose.foundation.content.consume
import androidx.compose.foundation.content.contentReceiver
import androidx.compose.foundation.content.hasMediaType
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.features.secrets.LocalComposerSecretPaste
import si.goat.mobile.features.secrets.withoutPastedKeys
import si.goat.mobile.features.threads.detail.LocalComposerLongPaste
import si.goat.mobile.features.threads.detail.ThreadLongPaste
import si.goat.mobile.designsystem.components.ComposerTextFieldSynchronizer
import si.goat.mobile.designsystem.components.extractClipboardImageUris
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatType
import si.goat.mobile.designsystem.theme.iconMuted

private val ThreadComposerFieldVerticalPadding = 8.dp

/**
 * Thread composer input field with IME-safe inline `$skill`, `@mention`, and `/command`
 * highlighting via [ComposerInlineTokenVisualTransformation].
 *
 * Preserves [ComposerTextFieldSynchronizer] two-phase Hangul IME safety and clipboard image paste
 * without modifying shared design-system components or `NewTaskDraftScreen.kt`.
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
internal fun ThreadComposerInlineField(
    value: String,
    onValueChange: (String) -> Unit,
    placeholder: String,
    modifier: Modifier = Modifier,
    maxLines: Int = 6,
    enabled: Boolean = true,
    keyboardOptions: KeyboardOptions = KeyboardOptions.Default,
    keyboardActions: KeyboardActions = KeyboardActions.Default,
    onTextLayout: (TextLayoutResult) -> Unit = {},
    externalRevision: Long = 0L,
    resetKey: Any? = null,
    onSelectionChange: ((Int) -> Unit)? = null,
    onPasteImageUris: ((List<Uri>) -> Unit)? = null,
    /** The text on screen. The composer passes its own, to lay itself out by the same text. */
    sync: ComposerTextFieldSynchronizer = remember(resetKey) { ComposerTextFieldSynchronizer(value, externalRevision) },
) {
    val colors = GoatTheme.colors
    val textColor = if (enabled) colors.foreground else colors.iconMuted
    val textStyle = remember(textColor) { GoatType.Input.copy(color = textColor) }
    val cursorBrush = remember(colors.focus) { SolidColor(colors.focus) }
    val visualTransformation = rememberThreadComposerTokens()
    val longPaste = LocalComposerLongPaste.current
    val secretPaste = LocalComposerSecretPaste.current
    val currentValue: TextFieldValue = sync.previewExternal(
        externalText = value,
        externalRevision = externalRevision,
    )
    SideEffect {
        sync.commitExternal(
            externalText = value,
            externalRevision = externalRevision,
        )
    }

    val receiveModifier = if (onPasteImageUris != null) {
        val listener = remember(onPasteImageUris) {
            ReceiveContentListener { transferableContent: TransferableContent ->
                if (!transferableContent.hasMediaType(MediaType.Image)) {
                    return@ReceiveContentListener transferableContent
                }
                val uris = extractClipboardImageUris(transferableContent.clipEntry.clipData)
                if (uris.isNotEmpty()) {
                    onPasteImageUris(uris)
                    transferableContent.consume { item -> item.uri != null && item.uri in uris }
                } else {
                    transferableContent
                }
            }
        }
        Modifier.contentReceiver(listener)
    } else {
        Modifier
    }

    BasicTextField(
        value = currentValue,
        onValueChange = change@{ typed ->
            val whole = ComposerMentionLinks.keepWhole(sync.value, typed)
            val next = secretPaste?.let { withoutPastedKeys(sync.value, whole, it) } ?: whole
            // Left out of the field, which then shows its own value again.
            if (longPaste != null && ThreadLongPaste.insertedText(sync.value.text, next.text)?.let(longPaste) == true) return@change
            val prevSelectionEnd = sync.value.selection.end
            val changedText = sync.onLocalChange(next)
            if (changedText != null) onValueChange(changedText)
            if (changedText != null || next.selection.end != prevSelectionEnd) {
                onSelectionChange?.invoke(next.selection.end)
            }
        },
        modifier = modifier
            .then(receiveModifier)
            .fillMaxWidth()
            .heightIn(min = GoatLayout.MinTouchTarget)
            .semantics { contentDescription = placeholder },
        enabled = enabled,
        textStyle = textStyle,
        maxLines = maxLines.coerceAtLeast(1),
        cursorBrush = cursorBrush,
        visualTransformation = visualTransformation,
        keyboardOptions = keyboardOptions,
        keyboardActions = keyboardActions,
        onTextLayout = onTextLayout,
        decorationBox = { innerTextField ->
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(vertical = ThreadComposerFieldVerticalPadding),
                contentAlignment = Alignment.CenterStart,
            ) {
                if (currentValue.text.isEmpty()) {
                    Text(
                        text = placeholder,
                        style = GoatType.Input,
                        color = colors.iconMuted,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                innerTextField()
            }
        },
    )
}

/** What the thread's field shows for its text: mentions as labels, and marked tokens. */
@Composable
internal fun rememberThreadComposerTokens(): VisualTransformation {
    val colors = GoatTheme.colors
    return remember(colors) { ComposerInlineTokenVisualTransformation(colors = colors, includeSlashCommands = true) }
}
