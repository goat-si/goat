package si.goat.mobile.features.voice.live

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.ArrowUpward
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.requestFocusWhenShown
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/** The words being typed to one call. They outlive the card, which folds whenever the person looks at a thread. */
@Stable
class LiveVoiceTypedDraft {
    var text by mutableStateOf("")
    var isOpen by mutableStateOf(false)
}

/**
 * Types to the call instead of speaking, for a noisy room or a name that is hard to say. The words go to the voice
 * session as one user turn, and the computer sends them back as a caption. They stay in the field until they were sent.
 */
@Composable
internal fun LiveVoiceTypedReply(
    draft: LiveVoiceTypedDraft,
    onSend: (text: String, onSent: (Boolean) -> Unit) -> Unit,
    onClose: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val text = draft.text
    var sending by remember { mutableStateOf(false) }
    var failed by remember { mutableStateOf(false) }
    val focus = remember { FocusRequester() }
    LaunchedEffect(focus) { focus.requestFocusWhenShown() }
    val canSend = text.isNotBlank() && !sending && withinCodePoints(text.trim(), LIVE_V2_MAX_TEXT)
    val send = {
        if (canSend) {
            sending = true
            failed = false
            val sent = text
            onSend(sent) { delivered ->
                sending = false
                failed = !delivered
                // The person may already be typing the next words.
                if (delivered && draft.text == sent) draft.text = ""
            }
        }
    }
    Column(modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            OutlinedTextField(
                value = text,
                onValueChange = {
                    draft.text = it
                    failed = false
                },
                placeholder = {
                    Text(stringResource(R.string.b22_voice_type_hint), style = LiveVoiceV2OverlayTokens.CaptionBodyStyle)
                },
                textStyle = LiveVoiceV2OverlayTokens.CaptionBodyStyle,
                maxLines = 3,
                isError = failed,
                keyboardOptions = KeyboardOptions(
                    capitalization = KeyboardCapitalization.Sentences,
                    imeAction = ImeAction.Send,
                ),
                keyboardActions = KeyboardActions(onSend = { send() }),
                modifier = Modifier.weight(1f).focusRequester(focus),
            )
            IconButton(onClick = send, enabled = canSend, modifier = Modifier.size(GoatTokens.MinTouchTarget)) {
                Box(
                    modifier = Modifier.size(GoatLayout.ComposerActionCircle).clip(CircleShape)
                        .background(if (canSend) colors.primary else colors.groupedCard),
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(
                        Icons.Rounded.ArrowUpward, stringResource(R.string.b22_voice_send),
                        tint = if (canSend) colors.onPrimary else colors.foregroundTertiary, modifier = Modifier.size(18.dp),
                    )
                }
            }
            IconButton(onClick = onClose, modifier = Modifier.size(GoatTokens.MinTouchTarget)) {
                Icon(
                    Icons.Rounded.Close, stringResource(R.string.b22_voice_stop_typing),
                    tint = colors.foregroundMuted, modifier = Modifier.size(18.dp),
                )
            }
        }
        if (failed) {
            Text(
                text = stringResource(R.string.b22_voice_type_failed),
                style = LiveVoiceV2OverlayTokens.ErrorBodyStyle,
                color = colors.danger,
                modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
            )
        }
    }
}
