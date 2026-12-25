package si.goat.mobile.features.devtools.terminal

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.key
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.lifecycle.viewmodel.compose.viewModel
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/** The bar below the terminal: read only, browse mode, or the keyboard's hidden field with the key bar. */
@Composable
internal fun TerminalInputArea(
    state: TerminalUiState,
    viewModel: TerminalViewModel,
    liveInput: TerminalLiveInput,
    interactive: Boolean,
    focusRequester: FocusRequester,
    focusAfterBrowse: Boolean,
    onFocusAfterBrowse: (Boolean) -> Unit,
    onPaste: () -> Unit,
    onFlush: () -> Unit,
    onOpenCompose: () -> Unit,
    onToggleBrowse: () -> Unit,
    onAttachOutput: () -> Unit,
) {
    val colors = GoatTheme.colors
    val keyboard = LocalSoftwareKeyboardController.current
    val ctrlHint = stringResource(R.string.b25_a4_ctrl_hint)
    val inputHint = stringResource(R.string.b25_a4_input_hint)
    if (!state.access.canOperate) {
        TerminalReadOnlyBar()
    } else if (state.browseMode) {
        TerminalBrowseModeBar(
            onExitBrowseMode = {
                onFocusAfterBrowse(true)
                viewModel.exitBrowseMode()
            },
            onAttachOutput = onAttachOutput,
        )
    } else {
        LaunchedEffect(focusAfterBrowse) {
            if (focusAfterBrowse) {
                onFocusAfterBrowse(false)
                runCatching { focusRequester.requestFocus() }
                keyboard?.show()
            }
        }
        // Lightweight inline terminal input receiver feeding directly into the PTY while
        // preserving a clean full-bleed canvas (command text renders inline on the prompt
        // line inside TerminalViewportCard) and TalkBack / contact-sheet accessibility.
        if (state.liveInputEnabled) TerminalLiveInputField(
            input = liveInput,
            enabled = interactive,
            keyboardOptions = TERMINAL_KEYBOARD,
            onKeys = { keys ->
                val modified = viewModel.uiState.value.pendingModifier != null
                val wantsPaste = viewModel.sendLiveInput(keys)
                if (modified) liveInput.reset()
                if (wantsPaste) onPaste()
            },
            onPasteShortcut = onPaste,
            modifier = Modifier.focusRequester(focusRequester),
        ) else BasicTextField(
            value = state.commandInput,
            onValueChange = viewModel::updateCommandInput,
            enabled = interactive,
            singleLine = true,
            textStyle = GoatTokens.MonoStyle.copy(color = Color.Transparent),
            cursorBrush = SolidColor(Color.Transparent),
            keyboardOptions = TERMINAL_KEYBOARD,
            keyboardActions = KeyboardActions(
                onSend = { viewModel.submitCommand() },
            ),
            modifier = Modifier
                .fillMaxWidth()
                .focusRequester(focusRequester)
                .padding(horizontal = 12.dp)
                .semantics {
                    contentDescription = if (state.ctrlModifierActive) {
                        ctrlHint
                    } else {
                        inputHint
                    }
                },
            decorationBox = { inner ->
                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = if (state.ctrlModifierActive && state.commandInput.isEmpty()) 24.dp else 1.dp),
                    contentAlignment = Alignment.CenterStart,
                ) {
                    if (state.ctrlModifierActive && state.commandInput.isEmpty()) {
                        Text(
                            text = ctrlHint,
                            style = GoatTokens.MonoStyle,
                            color = colors.foregroundMuted,
                        )
                    }
                    Box(modifier = Modifier.alpha(0f)) { inner() }
                }
            },
        )
        TerminalQuickKeysRow(
            enabled = interactive,
            platform = viewModel.hostPlatform(),
            activeModifier = state.pendingModifier,
            onToggleModifier = { onFlush(); viewModel.toggleModifier(it) },
            onSendKey = { onFlush(); viewModel.sendQuickKey(it) },
            onPaste = onPaste,
            onClear = viewModel::clearScrollback,
            onOpenCompose = onOpenCompose,
            onBrowse = onToggleBrowse,
            onDismissKeyboard = { keyboard?.hide() },
        )
    }
}

/** Persistent queue recovery card, strictly separate from transient notifications. */
@Composable
internal fun TerminalFailedInputsCard(state: TerminalUiState, onRetry: () -> Unit, onDiscard: () -> Unit) {
    if (state.activeFailedQueuedCount <= 0) return
    val colors = GoatTheme.colors
    Surface(
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.dangerSurface,
        border = BorderStroke(GoatTokens.BorderWidth, colors.dangerBorder),
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 12.dp, vertical = 6.dp),
    ) {
        Column(
            modifier = Modifier.padding(12.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(
                text = stringResource(R.string.b25_a4_inputs_kept, state.activeFailedQueueError ?: stringResource(R.string.b25_a4_send_failed), state.activeFailedQueuedCount),
                style = MaterialTheme.typography.bodySmall,
                color = colors.danger,
            )
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Button(
                    onClick = onRetry,
                    shape = RoundedCornerShape(10.dp),
                    colors = ButtonDefaults.buttonColors(
                        containerColor = colors.primary,
                        contentColor = colors.onPrimary,
                    ),
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Text(stringResource(R.string.library_rn_1c79d42e902ff431))
                }
                OutlinedButton(
                    onClick = onDiscard,
                    shape = RoundedCornerShape(10.dp),
                    border = BorderStroke(GoatTokens.BorderWidth, colors.dangerBorder),
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Text(stringResource(R.string.library_rn_bf5602410d695db3), color = colors.danger)
                }
            }
        }
    }
}

/** Full Unicode keyboard (Korean, CJK) without autocorrect: what is typed is what the shell gets. */
private val TERMINAL_KEYBOARD = KeyboardOptions(
    keyboardType = KeyboardType.Text,
    autoCorrectEnabled = false,
    imeAction = ImeAction.Send,
)
