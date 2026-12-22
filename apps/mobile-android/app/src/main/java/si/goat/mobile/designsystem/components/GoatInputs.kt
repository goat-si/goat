package si.goat.mobile.designsystem.components

import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.TextStyle
import androidx.compose.animation.core.animateDpAsState
import androidx.compose.animation.core.tween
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
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.Text
import androidx.compose.material3.ripple
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.error
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatType
import si.goat.mobile.designsystem.theme.iconMuted

// iOS input chrome: 12pt radius, 12pt padding (GitWriteComponents.swift:47-58).
private val InputRadius = 12.dp
private val InputPadding = 12.dp

// GitMonochromeToggleStyle track 48x28, thumb 22 with 3pt inset (GitWriteComponents.swift:20-31).
private val SwitchTrackWidth = 48.dp
private val SwitchTrackHeight = 28.dp
private val SwitchThumbSize = 22.dp
private val SwitchThumbInset = 3.dp
private const val SwitchAnimationMs = 150
private const val DisabledAlpha = 0.5f

/**
 * Plain text input in a recessed well: `groupedCard` fill, 12dp radius, 1dp hairline border and
 * 12dp padding, with the editor filling the whole well so a tap anywhere focuses it.
 *
 * Mirrors the iOS plain-field chrome shared by Git Write (`gitInputChrome`,
 * `GitWriteComponents.swift:47-58`), pairing (`PairingSheetView.swift:103-109`), the Memory and
 * Notes editors, the Inbox custom answer and the Pull Request review note. [monospace] matches the
 * pairing code and terminal command fields; [secure] masks input like iOS `SecureField`.
 *
 * Android deviations: the border turns to the focus ink while focused (and danger ink with
 * [errorMessage], shown under the well and exposed as a TalkBack error), the well keeps a 48dp
 * minimum height, and [secure] also asks for a password keyboard without autocorrect.
 */
@Composable
fun GoatTextField(
    value: String,
    onValueChange: (String) -> Unit,
    placeholder: String,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
    singleLine: Boolean = true,
    minLines: Int = 1,
    maxLines: Int = if (singleLine) 1 else Int.MAX_VALUE,
    monospace: Boolean = false,
    secure: Boolean = false,
    errorMessage: String? = null,
    keyboardOptions: KeyboardOptions = KeyboardOptions.Default,
    keyboardActions: KeyboardActions = KeyboardActions.Default,
    contentDescription: String = placeholder,
    visualTransformation: VisualTransformation = VisualTransformation.None,
) {
    GoatTextFieldWell(
        isEmpty = value.isEmpty(),
        editor = { parts ->
            BasicTextField(
                value = value,
                onValueChange = onValueChange,
                enabled = enabled,
                singleLine = singleLine,
                minLines = minLines,
                maxLines = maxLines,
                textStyle = parts.textStyle,
                cursorBrush = parts.cursorBrush,
                visualTransformation = parts.visualTransformation,
                keyboardOptions = parts.keyboardOptions,
                keyboardActions = keyboardActions,
                interactionSource = parts.interactionSource,
                modifier = parts.modifier,
                decorationBox = parts.decorationBox,
            )
        },
        placeholder = placeholder,
        modifier = modifier,
        enabled = enabled,
        singleLine = singleLine,
        maxLines = maxLines,
        monospace = monospace,
        secure = secure,
        errorMessage = errorMessage,
        keyboardOptions = keyboardOptions,
        contentDescription = contentDescription,
        visualTransformation = visualTransformation,
    )
}

/** The same field for text whose caret and selection the caller needs, such as a draft with mentions. */
@Composable
fun GoatTextField(
    value: TextFieldValue,
    onValueChange: (TextFieldValue) -> Unit,
    placeholder: String,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
    singleLine: Boolean = true,
    minLines: Int = 1,
    maxLines: Int = if (singleLine) 1 else Int.MAX_VALUE,
    monospace: Boolean = false,
    secure: Boolean = false,
    errorMessage: String? = null,
    keyboardOptions: KeyboardOptions = KeyboardOptions.Default,
    keyboardActions: KeyboardActions = KeyboardActions.Default,
    contentDescription: String = placeholder,
    visualTransformation: VisualTransformation = VisualTransformation.None,
) {
    GoatTextFieldWell(
        isEmpty = value.text.isEmpty(),
        editor = { parts ->
            BasicTextField(
                value = value,
                onValueChange = onValueChange,
                enabled = enabled,
                singleLine = singleLine,
                minLines = minLines,
                maxLines = maxLines,
                textStyle = parts.textStyle,
                cursorBrush = parts.cursorBrush,
                visualTransformation = parts.visualTransformation,
                keyboardOptions = parts.keyboardOptions,
                keyboardActions = keyboardActions,
                interactionSource = parts.interactionSource,
                modifier = parts.modifier,
                decorationBox = parts.decorationBox,
            )
        },
        placeholder = placeholder,
        modifier = modifier,
        enabled = enabled,
        singleLine = singleLine,
        maxLines = maxLines,
        monospace = monospace,
        secure = secure,
        errorMessage = errorMessage,
        keyboardOptions = keyboardOptions,
        contentDescription = contentDescription,
        visualTransformation = visualTransformation,
    )
}

/** What both kinds of [GoatTextField] hand to their editor. */
private class GoatEditorParts(
    val textStyle: TextStyle,
    val cursorBrush: Brush,
    val visualTransformation: VisualTransformation,
    val keyboardOptions: KeyboardOptions,
    val interactionSource: MutableInteractionSource,
    val modifier: Modifier,
    val decorationBox: @Composable (innerTextField: @Composable () -> Unit) -> Unit,
)

@Composable
private fun GoatTextFieldWell(
    isEmpty: Boolean,
    editor: @Composable (GoatEditorParts) -> Unit,
    placeholder: String,
    modifier: Modifier,
    enabled: Boolean,
    singleLine: Boolean,
    maxLines: Int,
    monospace: Boolean,
    secure: Boolean,
    errorMessage: String?,
    keyboardOptions: KeyboardOptions,
    contentDescription: String,
    visualTransformation: VisualTransformation,
) {
    val colors = GoatTheme.colors
    val shape = RoundedCornerShape(InputRadius)
    val interactionSource = remember { MutableInteractionSource() }
    val focused by interactionSource.collectIsFocusedAsState()
    val baseStyle = if (monospace) GoatType.Input.copy(fontFamily = FontFamily.Monospace) else GoatType.Input
    val borderColor = when {
        errorMessage != null -> colors.danger
        focused -> colors.focus
        else -> colors.border
    }

    Column(modifier = modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(4.dp)) {
    editor(GoatEditorParts(
        textStyle = baseStyle.copy(color = if (enabled) colors.foreground else colors.iconMuted),
        cursorBrush = SolidColor(colors.focus),
        visualTransformation = if (secure) PasswordVisualTransformation() else visualTransformation,
        keyboardOptions = goatTextFieldKeyboardOptions(keyboardOptions, secure),
        interactionSource = interactionSource,
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = GoatLayout.MinTouchTarget)
            .semantics {
                this.contentDescription = contentDescription
                if (errorMessage != null) error(errorMessage)
            },
        decorationBox = { innerTextField ->
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = GoatLayout.MinTouchTarget)
                    .clip(shape)
                    .background(colors.groupedCard, shape)
                    .border(GoatLayout.BorderWidth, borderColor, shape)
                    .padding(InputPadding),
                contentAlignment = if (singleLine) Alignment.CenterStart else Alignment.TopStart,
            ) {
                if (isEmpty) {
                    Text(
                        text = placeholder,
                        style = baseStyle,
                        color = colors.iconMuted,
                        maxLines = if (singleLine) 1 else maxLines,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                innerTextField()
            }
        },
    ))
    if (errorMessage != null) {
        // Visible as well as announced, so the error never rests on the red border alone.
        Text(
            text = errorMessage,
            style = GoatType.Caption,
            color = colors.danger,
            modifier = Modifier.padding(horizontal = 4.dp).clearAndSetSemantics { },
        )
    }
    }
}

/** Keyboard for [GoatTextField]: a secure field gets a password keyboard with autocorrect off. */
internal fun goatTextFieldKeyboardOptions(base: KeyboardOptions, secure: Boolean): KeyboardOptions =
    if (secure) base.copy(keyboardType = KeyboardType.Password, autoCorrectEnabled = false) else base

/**
 * Monochrome switch: a 48x28 capsule track (`primary` when on, the recessed `screen` well with a
 * hairline when off) and a 22dp thumb (`onPrimary` / `foregroundMuted`) sliding between ends.
 *
 * Mirrors iOS `GitMonochromeToggleStyle` (`GitWriteComponents.swift:5-44`); the GOAT Bot
 * routine switch (`GoatBotRoutineRowView.swift:148-183`) and the settings toggles take the same
 * monochrome look. [contentDescription] names the switch for TalkBack; inside a labelled row use
 * [GoatSwitchRow], which owns the toggle and the label.
 *
 * Android deviations: the off track is the `screen` well instead of iOS `groupedCard`, so it stays
 * visible on grouped sections (the iOS fill vanished there in Dark); TalkBack `Role.Switch` with
 * on/off state, a 48dp touch target and a circular ripple instead of the plain button style.
 */
@Composable
fun GoatSwitch(
    checked: Boolean,
    onCheckedChange: (Boolean) -> Unit,
    contentDescription: String,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
) {
    Box(
        modifier = modifier
            .sizeIn(minWidth = GoatLayout.MinTouchTarget, minHeight = GoatLayout.MinTouchTarget)
            .semantics { this.contentDescription = contentDescription }
            .toggleable(
                value = checked,
                enabled = enabled,
                role = Role.Switch,
                interactionSource = remember { MutableInteractionSource() },
                indication = ripple(bounded = false, radius = GoatLayout.MinTouchTarget / 2),
                onValueChange = onCheckedChange,
            ),
        contentAlignment = Alignment.Center,
    ) {
        GoatSwitchTrack(checked = checked, enabled = enabled)
    }
}

@Composable
private fun GoatSwitchTrack(checked: Boolean, enabled: Boolean) {
    val colors = GoatTheme.colors
    val thumbOffset by animateDpAsState(
        targetValue = if (checked) SwitchTrackWidth - SwitchThumbSize - SwitchThumbInset * 2 else 0.dp,
        animationSpec = tween(SwitchAnimationMs),
        label = "goatSwitchThumb",
    )
    Box(
        modifier = Modifier
            .size(SwitchTrackWidth, SwitchTrackHeight)
            .alpha(if (enabled) 1f else DisabledAlpha)
            .clip(CircleShape)
            .background(if (checked) colors.primary else colors.screen, CircleShape)
            .then(if (checked) Modifier else Modifier.border(GoatLayout.BorderWidth, colors.border, CircleShape))
            .padding(SwitchThumbInset),
        contentAlignment = Alignment.CenterStart,
    ) {
        Box(
            modifier = Modifier
                .offset(x = thumbOffset)
                .size(SwitchThumbSize)
                .clip(CircleShape)
                .background(if (checked) colors.onPrimary else colors.foregroundMuted, CircleShape),
        )
    }
}

/**
 * Settings-style toggle row: title, optional subtitle and leading symbol, and a trailing
 * [GoatSwitch]. The whole row is one TalkBack switch, so the label and state are read together.
 *
 * Mirrors iOS `SettingsSymbolToggle` (`Pages/SettingsPageChrome.swift:60-92`) with the monochrome
 * switch. Android deviations: 48dp minimum row height and a platform ripple on the row.
 */
@Composable
fun GoatSwitchRow(
    title: String,
    checked: Boolean,
    onCheckedChange: (Boolean) -> Unit,
    modifier: Modifier = Modifier,
    subtitle: String? = null,
    leading: (@Composable () -> Unit)? = null,
    enabled: Boolean = true,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = modifier
            .fillMaxWidth()
            .heightIn(min = GoatLayout.MinTouchTarget)
            .toggleable(value = checked, enabled = enabled, role = Role.Switch, onValueChange = onCheckedChange)
            .padding(horizontal = 16.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        if (leading != null) {
            // Disabled rows dim their label and symbol too, like GoatListRow.
            Box(
                modifier = Modifier.size(24.dp).alpha(if (enabled) 1f else DisabledAlpha),
                contentAlignment = Alignment.Center,
            ) { leading() }
        }
        Column(modifier = Modifier.weight(1f)) {
            Text(text = title, style = GoatType.RowTitle, color = if (enabled) colors.foreground else colors.iconMuted)
            if (subtitle != null) {
                Text(text = subtitle, style = GoatType.Caption, color = if (enabled) colors.foregroundMuted else colors.iconMuted)
            }
        }
        Box(modifier = Modifier.clearAndSetSemantics { }) {
            GoatSwitchTrack(checked = checked, enabled = enabled)
        }
    }
}
