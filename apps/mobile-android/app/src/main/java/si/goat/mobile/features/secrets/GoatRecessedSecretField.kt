package si.goat.mobile.features.secrets

import si.goat.mobile.designsystem.components.ownsKeyboard
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsFocusedAsState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicSecureTextField
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.input.TextFieldDecorator
import androidx.compose.foundation.text.input.TextFieldLineLimits
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.foundation.text.input.TextObfuscationMode
import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.ContentPaste
import androidx.compose.material.icons.outlined.Visibility
import androidx.compose.material.icons.outlined.VisibilityOff
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.Modifier
import androidx.compose.ui.autofill.AutofillNode
import androidx.compose.ui.autofill.AutofillType
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.layout.boundsInWindow
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.platform.LocalAutofill
import androidx.compose.ui.platform.LocalAutofillTree
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.editableText
import androidx.compose.ui.semantics.error
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import si.goat.mobile.designsystem.components.rememberBoundedClipboard
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.iconMuted

/** What a password manager may fill. Keys, tokens and cards stay [OFF], so nothing offers to store them elsewhere. */
enum class SecretAutofillMode { OFF, USERNAME, PASSWORD, ONE_TIME_CODE }

private const val LockedAlpha = 0.45f
private val FieldGlyphSize = 18.dp

/**
 * Entry field for one part of a secret: a recessed well with a hairline border, a reveal switch and a Paste button.
 *
 * The text is never copied out, never saved with the screen, and is hidden again when the app goes to the background. The clipboard
 * is read only when the person taps Paste. The caller keeps the screen out of screenshots with [SecureWindowEffect].
 */
@Composable
fun GoatRecessedSecretField(
    state: TextFieldState,
    label: String,
    modifier: Modifier = Modifier,
    placeholder: String = "",
    enabled: Boolean = true,
    sensitive: Boolean = true,
    autofill: SecretAutofillMode = SecretAutofillMode.OFF,
    keyboardType: KeyboardType = if (sensitive) KeyboardType.Password else KeyboardType.Ascii,
    imeAction: ImeAction = ImeAction.Done,
    errorMessage: String? = null,
    showPaste: Boolean = sensitive,
    onFocused: () -> Unit = {},
) {
    val colors = GoatTheme.colors
    val text = rememberSecretVaultText()
    val shape = RoundedCornerShape(GoatRadius.SegmentedTrack)
    val interactionSource = remember { MutableInteractionSource() }
    val focused by interactionSource.collectIsFocusedAsState()
    var revealed by remember(state) { mutableStateOf(false) }
    var clipboardWasEmpty by remember(state) { mutableStateOf(false) }
    val clipboard = rememberBoundedClipboard()
    val note = errorMessage ?: if (clipboardWasEmpty) text.clipboardEmpty else null

    LifecycleEventEffect(Lifecycle.Event.ON_STOP) { revealed = false }
    LaunchedEffect(focused) { if (focused) onFocused() }

    val textStyle = GoatTheme.type.input.copy(
        color = colors.foreground,
        fontFamily = if (sensitive) FontFamily.Monospace else GoatTheme.type.input.fontFamily,
    )
    val decorator = TextFieldDecorator { innerTextField ->
        Box(contentAlignment = Alignment.CenterStart) {
            if (state.text.isEmpty()) {
                Text(
                    text = placeholder,
                    style = GoatTheme.type.input,
                    color = colors.iconMuted,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.clearAndSetSemantics { },
                )
            }
            innerTextField()
        }
    }

    Column(modifier = modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Text(
            text = label,
            style = GoatTheme.type.caption,
            color = colors.foregroundMuted,
            modifier = Modifier.clearAndSetSemantics { },
        )
        Row(
            modifier = Modifier
                // Paste and reveal act on the field.
                .ownsKeyboard()
                .fillMaxWidth()
                .heightIn(min = GoatLayout.MinTouchTarget)
                .alpha(if (enabled) 1f else LockedAlpha)
                .clip(shape)
                .background(colors.groupedCard, shape)
                .border(
                    if (focused) GoatLayout.BorderWidth else GoatLayout.HairlineWidth,
                    when {
                        errorMessage != null -> colors.danger
                        focused -> colors.focus
                        else -> colors.border
                    },
                    shape,
                )
                .padding(start = 14.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            val fieldModifier = Modifier
                .fillMaxWidth()
                .padding(vertical = 12.dp)
                .secretAutofill(if (enabled) autofill else SecretAutofillMode.OFF) { state.setTextAndPlaceCursorAtEnd(it) }
                .semantics {
                    contentDescription = if (enabled) label else text.lockedField(label)
                    if (sensitive) stateDescription = if (revealed) text.shownState else text.hiddenState
                    if (errorMessage != null) error(errorMessage)
                    // BasicSecureTextField hides the characters on screen only: accessibility services would read the value itself.
                    if (sensitive && !revealed) editableText = AnnotatedString("•".repeat(state.text.length))
                }
            val keyboard = KeyboardOptions(keyboardType = keyboardType, autoCorrectEnabled = false, imeAction = imeAction)
            // BasicSecureTextField puts its modifier on an inner layout, where a weight for this row is lost.
            Box(Modifier.weight(1f)) {
                if (sensitive) {
                    BasicSecureTextField(
                        state = state,
                        modifier = fieldModifier,
                        enabled = enabled,
                        textStyle = textStyle,
                        keyboardOptions = keyboard,
                        interactionSource = interactionSource,
                        cursorBrush = SolidColor(colors.focus),
                        decorator = decorator,
                        textObfuscationMode = if (revealed) TextObfuscationMode.Visible else TextObfuscationMode.Hidden,
                    )
                } else {
                    BasicTextField(
                        state = state,
                        modifier = fieldModifier,
                        enabled = enabled,
                        textStyle = textStyle,
                        keyboardOptions = keyboard,
                        lineLimits = TextFieldLineLimits.SingleLine,
                        interactionSource = interactionSource,
                        cursorBrush = SolidColor(colors.focus),
                        decorator = decorator,
                    )
                }
            }
            if (showPaste) {
                FieldButton(Icons.Outlined.ContentPaste, "${text.paste}, $label", enabled) {
                    val pasted = clipboard.getText()?.text
                    clipboardWasEmpty = pasted.isNullOrBlank()
                    if (!pasted.isNullOrBlank()) state.setTextAndPlaceCursorAtEnd(pasted.trim())
                }
            }
            if (sensitive) {
                FieldButton(
                    icon = if (revealed) Icons.Outlined.VisibilityOff else Icons.Outlined.Visibility,
                    description = "${if (revealed) text.hide else text.reveal}, $label",
                    enabled = enabled,
                ) { revealed = !revealed }
            }
        }
        if (note != null) {
            Text(
                text = note,
                style = GoatTheme.type.caption,
                color = if (errorMessage != null) colors.danger else colors.foregroundMuted,
            )
        }
    }
}

@Composable
private fun FieldButton(icon: ImageVector, description: String, enabled: Boolean, onClick: () -> Unit) {
    IconButton(onClick = onClick, enabled = enabled, modifier = Modifier.size(GoatLayout.MinTouchTarget)) {
        Icon(icon, contentDescription = description, tint = GoatTheme.colors.foregroundMuted, modifier = Modifier.size(FieldGlyphSize))
    }
}

/** Offers the field to the system autofill service. Compose 1.7 has no content type semantics, so this uses its autofill nodes. */
@OptIn(ExperimentalComposeUiApi::class)
@Composable
private fun Modifier.secretAutofill(mode: SecretAutofillMode, onFill: (String) -> Unit): Modifier {
    val type = when (mode) {
        SecretAutofillMode.OFF -> return this
        SecretAutofillMode.USERNAME -> AutofillType.Username
        SecretAutofillMode.PASSWORD -> AutofillType.Password
        SecretAutofillMode.ONE_TIME_CODE -> AutofillType.SmsOtpCode
    }
    val currentOnFill by rememberUpdatedState(onFill)
    val node = remember(type) { AutofillNode(listOf(type), onFill = { currentOnFill(it) }) }
    val tree = LocalAutofillTree.current
    val service = LocalAutofill.current
    DisposableEffect(tree, node) {
        tree += node
        onDispose { tree.children.remove(node.id) }
    }
    return this
        .onGloballyPositioned { node.boundingBox = it.boundsInWindow() }
        .onFocusChanged {
            if (node.boundingBox == null) return@onFocusChanged
            if (it.isFocused) service?.requestAutofillForNode(node) else service?.cancelAutofillForNode(node)
        }
}
