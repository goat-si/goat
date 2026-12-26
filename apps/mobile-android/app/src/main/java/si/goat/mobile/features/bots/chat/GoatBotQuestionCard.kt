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
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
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
 * A question of the bot, with its answers as lettered rows. A tap chooses one and can still be changed, and the button below
 * sends it. "Something else" opens a field, takes the choice back, and the same button sends the words. What was chosen or
 * written belongs to this question. It stays when sending fails, and through a rotation.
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
    @Suppress("NAME_SHADOWING")
    val canAnswer = canAnswer && entry.isAwaited
    val answerIndex = entry.answerIndex
    val picked = answerIndex?.let { index -> entry.options.getOrNull(index) }
    val customAnswered = entry.answeredText?.takeIf { it.isNotBlank() }
    val open = entry.isQuestionOpen
    // The option itself and never its row: after a restore another option can stand there.
    val choiceKeys = entry.options.mapIndexed { index, option -> "${entry.optionValues?.getOrNull(index) ?: option}\n$option" }
    var chosenKey by rememberSaveable(entry.rowKey) { mutableStateOf<String?>(null) }
    val chosen = choiceKeys.indexOf(chosenKey).takeIf { it >= 0 }
    var freeformOpen by rememberSaveable(entry.rowKey) { mutableStateOf(false) }
    var freeformText by rememberSaveable(entry.rowKey) { mutableStateOf("") }
    // Only an answer that landed clears them, never one that failed.
    LaunchedEffect(open) {
        if (!open) {
            chosenKey = null
            freeformText = ""
            freeformOpen = false
        }
    }
    val sendingLabel = stringResource(R.string.bot_chat_receipt_sending)
    val choices = stringResource(R.string.b34_question_choices)

    GoatBotInsetCard(modifier = if (open) Modifier.semantics { contentDescription = choices } else Modifier) {
        if (entry.closing != null) {
            ClosedRow(stringResource(entry.closing.word))
        } else if (answerIndex != null && picked != null) {
            AnsweredRow(GoatBotQuestionCopy.choiceLetter(answerIndex), picked, sendingLabel.takeIf { isSending })
        } else if (customAnswered != null) {
            AnsweredRow(GoatBotQuestionCopy.choiceLetter(entry.options.size).takeIf { entry.form == null && entry.isOwnAnswer }, customAnswered, null)
        } else {
            if (!entry.isAwaited) Text(stringResource(R.string.b23t_input_process_gone), style = MaterialTheme.typography.bodyMedium, color = GoatTheme.colors.foregroundMuted)
            if (entry.isTextCut) Text(stringResource(R.string.b34_question_cut), style = MaterialTheme.typography.bodyMedium, color = GoatTheme.colors.warning)
            Column(Modifier.fillMaxWidth().selectableGroup()) {
                entry.options.forEachIndexed { index, option ->
                    ChoiceRow(
                        letter = GoatBotQuestionCopy.choiceLetter(index),
                        text = option,
                        spoken = GoatBotQuestionCopy.choiceLabel(index, option),
                        selected = chosen == index,
                        enabled = canAnswer,
                    ) {
                        chosenKey = choiceKeys[index]
                        freeformOpen = false
                    }
                }
                if (entry.allowsOwnAnswer) {
                    val other = stringResource(R.string.b34_question_other)
                    ChoiceRow(
                        letter = GoatBotQuestionCopy.choiceLetter(entry.options.size),
                        text = other,
                        spoken = "$other. ${stringResource(R.string.b34_question_other_hint)}",
                        selected = freeformOpen,
                        enabled = canAnswer,
                        muted = true,
                    ) {
                        chosenKey = null
                        if (onAnswerFreeform != null) freeformOpen = true else onSomethingElse?.invoke()
                    }
                }
            }
            val ownAnswer = onAnswerFreeform.takeIf { freeformOpen && entry.allowsOwnAnswer }
            val ready = canAnswer && entry.isRequestHere && !isSending && if (ownAnswer != null) freeformText.isNotBlank() else chosen != null
            val send = { if (ready) ownAnswer?.invoke(freeformText.trim()) ?: chosen?.let(onAnswer) }
            if (ownAnswer != null) OwnAnswerField(freeformText, { freeformText = it }, enabled = canAnswer && !isSending, onSend = { send() })
            PendingActionButton(
                label = if (isSending) sendingLabel else stringResource(R.string.b34_question_send_own),
                primary = ready,
                enabled = ready,
                onClick = { send() },
                modifier = Modifier.padding(top = 4.dp),
                fullWidth = true,
                maxLines = 2,
            )
        }
    }
}

@Composable
private fun ClosedRow(word: String) {
    Row(Modifier.fillMaxWidth().heightIn(min = GoatTokens.MinTouchTarget), verticalAlignment = Alignment.CenterVertically) {
        Text(word, style = MaterialTheme.typography.bodyLarge, color = GoatTheme.colors.foregroundMuted)
    }
}

@Composable
private fun AnsweredRow(letter: String?, answer: String, sending: String?) {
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
        if (letter != null) ChoiceBadge(letter, chosen = true)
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
private fun OwnAnswerField(text: String, onTextChange: (String) -> Unit, enabled: Boolean, onSend: () -> Unit) {
    val colors = GoatTheme.colors
    val hint = stringResource(R.string.b34_question_other_hint)
    // INV-03: a flat well, without a second border inside the bordered card.
    Box(
        modifier = Modifier
            .fillMaxWidth()
            .padding(top = 4.dp)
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
            keyboardActions = KeyboardActions(onSend = { onSend() }),
            modifier = Modifier.fillMaxWidth().semantics { contentDescription = hint },
        )
    }
}
