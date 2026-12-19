package si.goat.mobile.ui.features.thread

import androidx.compose.foundation.BorderStroke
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
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.HelpOutline
import androidx.compose.material.icons.rounded.CheckCircle
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.KeyboardArrowUp
import androidx.compose.material.icons.rounded.Stop
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import si.goat.mobile.core.PendingUserInput
import si.goat.mobile.core.RequestResponseCapability
import si.goat.mobile.core.UserInputQuestion
import si.goat.mobile.ui.components.GoatSurface
import si.goat.mobile.ui.components.GoatPill
import si.goat.mobile.ui.theme.GoatTheme

/** Draft read-outs the card renders; the view model owns the drafts (RN `use-selected-thread-requests.ts:300-333`). */
data class ThreadQuestionDraftView(
    val selectedValues: (questionId: String) -> List<String>,
    val customAnswer: (questionId: String) -> String,
)

/**
 * The pending question in the composer slot (RN `PendingUserInputCard.tsx:95-268`, `PendingUserInputBody.tsx`):
 * collapsed it is a bar ("User input needed", "N questions", chevron up, Stop); open it is a card with the questions,
 * their options (a tap selects or toggles, it never submits), "Or type a custom answer", "Submit answers" (enabled only
 * with valid answers) and "Dismiss without answering" when the request is dismissible.
 */
@Composable
internal fun ThreadPendingQuestionCard(
    request: PendingUserInput,
    drafts: ThreadQuestionDraftView,
    canSubmit: Boolean,
    canOperateThread: Boolean,
    responding: Boolean,
    collapsed: Boolean,
    maxHeight: Dp,
    onToggleCollapsed: () -> Unit,
    onSelectOption: (UserInputQuestion, String) -> Unit,
    onChangeCustomAnswer: (questionId: String, text: String) -> Unit,
    onSubmit: () -> Unit,
    onDismiss: () -> Unit,
    onStop: (() -> Unit)?,
    attachmentControl: (@Composable (questionId: String) -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    val count = request.questions.size
    val countLabel = if (count == 1) "1 question" else "$count questions"
    if (collapsed) {
        GoatPill(modifier = Modifier.fillMaxWidth(), containerColor = colors.card, verticalPadding = 4.dp) {
            Row(
                modifier = Modifier
                    .weight(1f)
                    .heightIn(min = 40.dp)
                    .workLogPressable(onTap = onToggleCollapsed, onLongPress = null)
                    .semantics { contentDescription = "Expand user input, $countLabel" },
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Icon(Icons.Outlined.HelpOutline, null, tint = colors.foregroundMuted, modifier = Modifier.size(13.dp))
                Text("User input needed", style = PendingBadgeStyle, color = colors.foregroundMuted)
                Text(countLabel, style = PendingNoteStyle, color = colors.foregroundTertiary, modifier = Modifier.weight(1f))
                Icon(Icons.Rounded.KeyboardArrowUp, null, tint = colors.foregroundTertiary, modifier = Modifier.size(16.dp))
            }
            onStop?.let { StopPill(enabled = canOperateThread, onClick = it) }
        }
        return
    }
    val canRespond = request.responseCapability != RequestResponseCapability.NOT_RESUMABLE
    val disabled = responding || !canRespond
    GoatSurface(shape = RoundedCornerShape(PendingCardRadius), modifier = Modifier.fillMaxWidth().heightIn(max = maxHeight)) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            Row(verticalAlignment = Alignment.Top) {
                Column(
                    modifier = Modifier
                        .weight(1f)
                        .workLogPressable(onTap = onToggleCollapsed, onLongPress = null)
                        .semantics { contentDescription = "Collapse user input" },
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        Icon(Icons.Outlined.HelpOutline, null, tint = colors.foregroundMuted, modifier = Modifier.size(13.dp))
                        Text("User input needed", style = PendingBadgeStyle, color = colors.foregroundMuted)
                    }
                    Text("Fill in the pending answers", style = PendingTitleStyle, color = colors.foreground)
                }
                Box(
                    Modifier.padding(start = 8.dp).size(32.dp).background(colors.groupedCard, CircleShape),
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(Icons.Rounded.KeyboardArrowDown, null, tint = colors.foregroundTertiary, modifier = Modifier.size(16.dp))
                }
                onStop?.let { StopPill(enabled = canOperateThread, onClick = it) }
            }
            Column(
                modifier = Modifier.weight(1f, fill = false).verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                if (!canRespond) {
                    Text(
                        "The provider process for this request is no longer available. Interrupt or restart the run to continue.",
                        style = PendingBodyStyle,
                        color = colors.foregroundMuted,
                    )
                }
                request.questions.forEach { question ->
                    QuestionBlock(question, drafts, disabled, onSelectOption, onChangeCustomAnswer, attachmentControl)
                }
            }
            PendingActionButton(
                label = "Submit answers",
                primary = canSubmit,
                enabled = canOperateThread && !disabled && canSubmit,
                onClick = onSubmit,
                modifier = Modifier.fillMaxWidth(),
            )
            if (request.dismissible) {
                TextButton(onClick = onDismiss, enabled = !responding, modifier = Modifier.fillMaxWidth()) {
                    Text("Dismiss without answering", color = colors.foreground)
                }
            }
            if (!canOperateThread) {
                Text("This connection cannot submit answers.", style = PendingNoteStyle, color = colors.foregroundTertiary)
            }
        }
    }
}

@Composable
private fun QuestionBlock(
    question: UserInputQuestion,
    drafts: ThreadQuestionDraftView,
    disabled: Boolean,
    onSelectOption: (UserInputQuestion, String) -> Unit,
    onChangeCustomAnswer: (String, String) -> Unit,
    attachmentControl: (@Composable (String) -> Unit)?,
) {
    val colors = GoatTheme.colors
    val selected = drafts.selectedValues(question.id)
    Column(Modifier.padding(top = 4.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        if (question.header.isNotBlank()) Text(question.header, style = PendingBadgeStyle, color = colors.foregroundMuted)
        Text(question.question, style = PendingBodyStyle, color = colors.foreground)
        question.options.forEach { option ->
            val value = option.value ?: option.label.trim()
            val isSelected = value in selected
            val shape = RoundedCornerShape(16.dp)
            val selection = if (question.multiSelect) {
                Modifier.toggleable(isSelected, enabled = !disabled, role = Role.Checkbox) { onSelectOption(question, value) }
            } else {
                Modifier.selectable(isSelected, enabled = !disabled, role = Role.RadioButton) { onSelectOption(question, value) }
            }
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = 48.dp)
                    .clip(shape)
                    .background(if (isSelected) colors.primary.copy(alpha = 0.1f) else colors.groupedCard, shape)
                    .border(BorderStroke(1.dp, if (isSelected) colors.primary else colors.border), shape)
                    .then(selection)
                    .padding(horizontal = 14.dp, vertical = 12.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    Text(
                        option.label,
                        style = PendingBodyStyle.copy(fontWeight = if (isSelected) FontWeight.Bold else FontWeight.Medium),
                        color = if (isSelected) colors.foreground else colors.foregroundMuted,
                    )
                    option.description?.takeIf { it != option.label }?.let {
                        Text(it, style = PendingBodyStyle, color = colors.foregroundMuted)
                    }
                }
                if (isSelected) Icon(Icons.Rounded.CheckCircle, null, tint = colors.primary, modifier = Modifier.size(18.dp))
            }
        }
        if (question.allowCustomAnswer) {
            CustomAnswerField(
                value = drafts.customAnswer(question.id),
                enabled = !disabled,
                onValueChange = { onChangeCustomAnswer(question.id, it) },
            )
            attachmentControl?.invoke(question.id)
        }
    }
}

/** RN `CustomAnswerInput.tsx:30-40`: "Or type a custom answer", min 54 high, rounded 16. */
@Composable
private fun CustomAnswerField(value: String, enabled: Boolean, onValueChange: (String) -> Unit) {
    val colors = GoatTheme.colors
    val shape = RoundedCornerShape(16.dp)
    BasicTextField(
        value = value,
        onValueChange = onValueChange,
        enabled = enabled,
        textStyle = PendingBodyStyle.copy(color = colors.foreground),
        cursorBrush = SolidColor(colors.foreground),
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = 54.dp)
            .background(colors.groupedCard, shape)
            .border(BorderStroke(1.dp, colors.border), shape)
            .padding(horizontal = 14.dp, vertical = 12.dp)
            .semantics { contentDescription = "Or type a custom answer" },
        decorationBox = { inner ->
            Box {
                if (value.isEmpty()) Text("Or type a custom answer", style = PendingBodyStyle, color = colors.foregroundTertiary)
                inner()
            }
        },
    )
}

/** RN `ControlPill` danger "Stop", 44 square (`PendingUserInputCard.tsx:105-114`). */
@Composable
private fun StopPill(enabled: Boolean, onClick: () -> Unit) {
    val colors = GoatTheme.colors
    Box(
        modifier = Modifier
            .padding(start = 8.dp)
            .size(44.dp)
            .clip(CircleShape)
            .background(colors.dangerSurface, CircleShape)
            .workLogPressable(onTap = if (enabled) onClick else null, onLongPress = null)
            .semantics { contentDescription = "Stop" },
        contentAlignment = Alignment.Center,
    ) {
        Icon(Icons.Rounded.Stop, null, tint = colors.danger, modifier = Modifier.size(18.dp))
    }
}
