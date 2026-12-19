package si.goat.mobile.features.goatbotfull

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.Send
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

@Composable
internal fun GoatBotEmptyChat(
    state: GoatBotFullUiState,
    botName: String,
    onDraft: (String) -> Unit,
    onRetry: () -> Unit,
) {
    val colors = GoatTheme.colors
    val snapshot = state.snapshot
    Column(
        modifier = Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(horizontal = 24.dp, vertical = 24.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        when (val loadState = state.loadState) {
            GoatBotLoadState.Idle, GoatBotLoadState.Loading -> {
                CircularProgressIndicator(
                    modifier = Modifier
                        .size(24.dp)
                        .semantics { contentDescription = GoatBotEmptyCopy.LOADING_ACCESSIBLE },
                    color = colors.foreground,
                    strokeWidth = 2.dp,
                )
                Text(
                    text = GoatBotEmptyCopy.LOADING,
                    style = MaterialTheme.typography.bodyLarge,
                    color = colors.foreground,
                )
            }
            is GoatBotLoadState.Failed -> {
                Text(
                    text = GoatBotEmptyCopy.historyFailure(botName),
                    style = MaterialTheme.typography.bodyLarge,
                    color = colors.foreground,
                )
                if (loadState.message.isNotBlank()) {
                    Text(
                        text = loadState.message,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                    )
                }
                TextButton(
                    onClick = onRetry,
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                    colors = ButtonDefaults.textButtonColors(contentColor = colors.foreground),
                ) {
                    Text("Try again", style = MaterialTheme.typography.labelLarge)
                }
            }
            is GoatBotLoadState.Loaded -> {
                val name = snapshot?.botName?.takeIf { it.isNotBlank() } ?: botName
                if (snapshot?.isOnline != true) {
                    Text(
                        text = GoatBotEmptyCopy.offline(name),
                        style = MaterialTheme.typography.bodyLarge,
                        color = colors.foreground,
                    )
                } else {
                    Text(
                        text = GoatBotEmptyCopy.ready(name),
                        style = MaterialTheme.typography.bodyLarge,
                        color = colors.foreground,
                    )
                    Text(
                        text = GoatBotEmptyCopy.STARTERS_LABEL,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                    )
                    GoatBotEmptyCopy.mainStarters.forEach { starter ->
                        TextButton(
                            onClick = { onDraft(starter.draft) },
                            modifier = Modifier
                                .fillMaxWidth()
                                .heightIn(min = GoatTokens.MinTouchTarget),
                            colors = ButtonDefaults.textButtonColors(contentColor = colors.foreground),
                        ) {
                            Text(
                                text = starter.label,
                                style = MaterialTheme.typography.bodyLarge,
                                modifier = Modifier.fillMaxWidth(),
                                textAlign = TextAlign.Start,
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
internal fun GoatBotComposer(
    text: String,
    botName: String,
    canSubmit: Boolean,
    onTextChange: (String) -> Unit,
    onSend: () -> Unit,
) {
    val colors = GoatTheme.colors
    val oversize = GoatBotComposerRules.isOversize(text)
    Column(modifier = Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 8.dp)) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.Bottom,
            horizontalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            OutlinedTextField(
                value = text,
                onValueChange = onTextChange,
                modifier = Modifier.weight(1f),
                textStyle = MaterialTheme.typography.bodyLarge.copy(color = colors.foreground),
                placeholder = {
                    Text(
                        text = GoatBotComposerRules.placeholder(botName),
                        style = MaterialTheme.typography.bodyLarge,
                    )
                },
                supportingText = if (oversize) {
                    {
                        Text(
                            text = GoatBotComposerRules.oversizeMessage(text),
                            style = MaterialTheme.typography.bodySmall,
                        )
                    }
                } else {
                    null
                },
                isError = oversize,
                minLines = 1,
                maxLines = 6,
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Send),
                keyboardActions = KeyboardActions(onSend = { if (canSubmit) onSend() }),
                shape = RoundedCornerShape(GoatTokens.CardRadius),
                colors = OutlinedTextFieldDefaults.colors(
                    focusedTextColor = colors.foreground,
                    unfocusedTextColor = colors.foreground,
                    focusedContainerColor = colors.card,
                    unfocusedContainerColor = colors.card,
                    cursorColor = colors.foreground,
                    focusedBorderColor = colors.foreground,
                    unfocusedBorderColor = colors.border,
                    errorBorderColor = colors.danger,
                    errorCursorColor = colors.danger,
                    focusedSupportingTextColor = colors.danger,
                    unfocusedSupportingTextColor = colors.danger,
                    errorSupportingTextColor = colors.danger,
                    focusedPlaceholderColor = colors.foregroundMuted,
                    unfocusedPlaceholderColor = colors.foregroundMuted,
                ),
            )
            IconButton(
                onClick = onSend,
                enabled = canSubmit,
                modifier = Modifier.size(GoatTokens.MinTouchTarget),
            ) {
                Icon(
                    imageVector = Icons.AutoMirrored.Rounded.Send,
                    contentDescription = "Send message",
                    tint = if (canSubmit) colors.foreground else colors.foregroundMuted,
                )
            }
        }
    }
}

@Composable
internal fun GoatBotNotice(message: String, danger: Boolean, onDismiss: () -> Unit) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            text = message,
            style = MaterialTheme.typography.bodySmall,
            color = if (danger) colors.danger else colors.foreground,
            modifier = Modifier.weight(1f),
        )
        IconButton(
            onClick = onDismiss,
            modifier = Modifier.size(GoatTokens.MinTouchTarget),
        ) {
            Icon(
                imageVector = Icons.Outlined.Close,
                contentDescription = "Dismiss",
                tint = colors.foreground,
            )
        }
    }
}
