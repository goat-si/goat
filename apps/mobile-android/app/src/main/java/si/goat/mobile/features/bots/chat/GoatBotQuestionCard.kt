package si.goat.mobile.features.bots.chat

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.threads.detail.PendingActionButton

/**
 * A question of the bot, with its answers as lettered rows. A tap chooses one and can still be changed, the button below
 * sends it, as on the thread card. "Something else" opens a field with a button of its own, and takes the choice back.
 * What was chosen or written belongs to this question. It stays when sending fails, and through a rotation.
 */
@Composable
internal fun GoatBotQuestionCard(
    entry: GoatBotEntry.Bot,
    canAnswer: Boolean,
    onAnswer: (Int) -> Unit,
    onAnswerFreeform: ((String) -> Unit)? = null,
    onSomethingElse: (() -> Unit)? = null,
    isSending: Boolean = false,
) {
    val colors = GoatTheme.colors
    val answerIndex = entry.answerIndex
    val picked = answerIndex?.let { index -> entry.options.getOrNull(index) }
    val customAnswered = entry.answeredText?.takeIf { it.isNotBlank() }
    val open = picked == null && customAnswered == null
    var chosen by rememberSaveable(entry.id, entry.options) { mutableStateOf<Int?>(null) }
    var freeformOpen by rememberSaveable(entry.id) { mutableStateOf(false) }
    var freeformText by rememberSaveable(entry.id) { mutableStateOf("") }
    // Only an answer that landed clears them, never one that failed.
    LaunchedEffect(open) {
        if (!open) {
            chosen = null
            freeformText = ""
            freeformOpen = false
        }
    }
    val sendingLabel = stringResource(R.string.bot_chat_receipt_sending)
    val choices = stringResource(R.string.b34_question_choices)

    GoatBotInsetCard(modifier = if (open) Modifier.semantics { contentDescription = choices } else Modifier) {
        if (answerIndex != null && picked != null) {
            AnsweredRow(GoatBotQuestionCopy.choiceLetter(answerIndex), picked, sendingLabel.takeIf { isSending })
        } else if (customAnswered != null) {
            AnsweredRow(GoatBotQuestionCopy.choiceLetter(entry.options.size), customAnswered, null)
        } else {
            Column(Modifier.fillMaxWidth().selectableGroup()) {
                entry.options.forEachIndexed { index, option ->
                    ChoiceRow(
                        letter = GoatBotQuestionCopy.choiceLetter(index),
                        text = option,
                        spoken = GoatBotQuestionCopy.choiceLabel(index, option),
                        selected = chosen == index,
                        enabled = canAnswer,
                    ) {
                        chosen = index
                        freeformOpen = false
                    }
                }
                val other = stringResource(R.string.b34_question_other)
                ChoiceRow(
                    letter = GoatBotQuestionCopy.choiceLetter(entry.options.size),
                    text = other,
                    spoken = "$other. ${stringResource(R.string.b34_question_other_hint)}",
                    selected = freeformOpen,
                    enabled = canAnswer,
                    muted = true,
                ) {
                    chosen = null
                    if (onAnswerFreeform != null) freeformOpen = !freeformOpen else onSomethingElse?.invoke()
                }
            }
            if (freeformOpen && onAnswerFreeform != null) {
                OwnAnswer(freeformText, { freeformText = it }, enabled = canAnswer && !isSending, sendingLabel = sendingLabel.takeIf { isSending }, onSend = onAnswerFreeform)
            } else {
                PendingActionButton(
                    label = stringResource(R.string.b23t_input_submit),
                    primary = chosen != null,
                    enabled = canAnswer && !isSending && chosen != null,
                    onClick = { chosen?.let(onAnswer) },
                    modifier = Modifier.padding(top = 4.dp),
                    fullWidth = true,
                )
            }
        }
    }
}

@Composable
private fun AnsweredRow(letter: String, answer: String, sending: String?) {
    val colors = GoatTheme.colors
    val spoken = listOfNotNull(stringResource(R.string.b34_question_answered, answer), sending).joinToString(", ")
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.MinTouchTarget)
            .semantics(mergeDescendants = true) { contentDescription = spoken },
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        ChoiceBadge(letter, chosen = true)
        Text(answer, style = MaterialTheme.typography.bodyLarge, color = colors.foreground, modifier = Modifier.weight(1f))
        if (sending != null) Text(sending, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
    }
}

@Composable
private fun ChoiceRow(letter: String, text: String, spoken: String, selected: Boolean, enabled: Boolean, muted: Boolean = false, onClick: () -> Unit) {
    val colors = GoatTheme.colors
    val shape = RoundedCornerShape(12.dp)
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.MinTouchTarget)
            .clip(shape)
            .background(if (selected) colors.primary.copy(alpha = 0.1f) else colors.primary.copy(alpha = 0f), shape)
            .alpha(if (enabled) 1f else 0.5f)
            .selectable(selected, enabled = enabled, role = Role.RadioButton, onClick = onClick)
            .semantics(mergeDescendants = true) { contentDescription = spoken }
            .padding(horizontal = 6.dp, vertical = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        ChoiceBadge(letter, chosen = selected)
        Text(
            text = text,
            style = MaterialTheme.typography.bodyLarge,
            color = if (muted && !selected) colors.foregroundMuted else colors.foreground,
            modifier = Modifier.weight(1f),
        )
        RadioMark(selected)
    }
}

/** Shows before the first tap that a row is chosen here and not sent. */
@Composable
private fun RadioMark(selected: Boolean) {
    val colors = GoatTheme.colors
    Box(
        Modifier.size(20.dp).border(GoatTokens.BorderWidth, if (selected) colors.primary else colors.foregroundMuted, CircleShape),
        contentAlignment = Alignment.Center,
    ) {
        if (selected) Box(Modifier.size(10.dp).background(colors.primary, CircleShape))
    }
}

/** Round lettered badge. A person can also answer with the letter. */
@Composable
private fun ChoiceBadge(letter: String, chosen: Boolean) {
    val colors = GoatTheme.colors
    Box(
        modifier = Modifier
            .size(26.dp)
            .clip(CircleShape)
            .then(if (chosen) Modifier.background(colors.primary) else Modifier.border(GoatTokens.BorderWidth, colors.foregroundMuted, CircleShape)),
        contentAlignment = Alignment.Center,
    ) {
        Text(
            text = letter,
            style = MaterialTheme.typography.labelMedium.copy(fontSize = 12.sp, fontWeight = FontWeight.SemiBold),
            color = if (chosen) colors.onPrimary else colors.foregroundMuted,
        )
    }
}

@Composable
private fun OwnAnswer(text: String, onTextChange: (String) -> Unit, enabled: Boolean, sendingLabel: String?, onSend: (String) -> Unit) {
    val colors = GoatTheme.colors
    val hint = stringResource(R.string.b34_question_other_hint)
    val answer = text.trim()
    val send = { if (enabled && answer.isNotEmpty()) onSend(answer) }
    Column(Modifier.fillMaxWidth().padding(top = 4.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        // INV-03: a flat well, without a second border inside the bordered card.
        Box(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = GoatTokens.MinTouchTarget)
                .clip(RoundedCornerShape(12.dp))
                .background(colors.card)
                .padding(horizontal = 12.dp, vertical = 10.dp),
            contentAlignment = Alignment.CenterStart,
        ) {
            if (text.isEmpty()) Text(hint, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
            BasicTextField(
                value = text,
                onValueChange = onTextChange,
                enabled = enabled,
                singleLine = true,
                textStyle = MaterialTheme.typography.bodyMedium.copy(color = colors.foreground),
                cursorBrush = SolidColor(colors.foreground),
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Send),
                keyboardActions = KeyboardActions(onSend = { send() }),
                modifier = Modifier.fillMaxWidth().semantics { contentDescription = hint },
            )
        }
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End) {
            TextButton(
                onClick = send,
                enabled = enabled && answer.isNotEmpty(),
                modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                colors = ButtonDefaults.textButtonColors(contentColor = colors.foreground, disabledContentColor = colors.foregroundMuted),
            ) {
                Text(sendingLabel ?: stringResource(R.string.b34_question_send_own), style = MaterialTheme.typography.labelLarge)
            }
        }
    }
}
