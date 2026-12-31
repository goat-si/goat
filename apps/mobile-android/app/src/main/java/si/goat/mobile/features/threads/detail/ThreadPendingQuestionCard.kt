package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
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
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import si.goat.mobile.designsystem.components.ComposerTextFieldSynchronizer
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.features.richcontent.markdown.RichMarkdownDocument
import si.goat.mobile.features.threads.PendingUserInput
import si.goat.mobile.features.threads.RequestResponseCapability
import si.goat.mobile.features.threads.UserInputQuestion
import si.goat.mobile.designsystem.components.GoatCard
import si.goat.mobile.designsystem.components.endCaptureOnRemoval
import si.goat.mobile.designsystem.components.GoatTextField
import si.goat.mobile.designsystem.theme.GoatTheme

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
    attachmentControl: (@Composable (questionId: String, enabled: Boolean, content: @Composable () -> Unit) -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    val count = request.questions.size
    val countLabel = pluralStringResource(R.plurals.b23t_questions, count, count)
    val expandLabel = stringResource(R.string.b23t_input_expand, countLabel)
    val collapseLabel = stringResource(R.string.b23t_input_collapse)
    if (collapsed) {
        GoatCard(
            modifier = Modifier.fillMaxWidth(),
            radius = 24.dp,
            contentPadding = androidx.compose.foundation.layout.PaddingValues(start = 16.dp, end = 4.dp, top = 4.dp, bottom = 4.dp),
        ) {
          Row(verticalAlignment = Alignment.CenterVertically) {
            Row(
                modifier = Modifier
                    .weight(1f)
                    .heightIn(min = 40.dp)
                    .workLogPressable(onTap = onToggleCollapsed, onLongPress = null)
                    .semantics { contentDescription = expandLabel },
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Icon(Icons.Outlined.HelpOutline, null, tint = colors.foregroundMuted, modifier = Modifier.size(13.dp))
                Text(stringResource(R.string.b23t_input_needed), style = PendingBadgeStyle, color = colors.foregroundMuted)
                Text(countLabel, style = PendingNoteStyle, color = colors.foregroundTertiary, modifier = Modifier.weight(1f))
                Icon(Icons.Rounded.KeyboardArrowUp, null, tint = colors.foregroundTertiary, modifier = Modifier.size(16.dp))
            }
            onStop?.let { StopPill(enabled = canOperateThread, onClick = it) }
          }
        }
        return
    }
    val canRespond = request.responseCapability != RequestResponseCapability.NOT_RESUMABLE
    val disabled = responding || !canRespond || !canOperateThread
    GoatCard(radius = PendingCardRadius, modifier = Modifier.fillMaxWidth().heightIn(max = maxHeight)) {
        Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
            Row(verticalAlignment = Alignment.Top) {
                // PendingUserInputCard.tsx:164-195 has one collapse target, including the chevron.
                Row(
                    modifier = Modifier.weight(1f)
                        .workLogPressable(onTap = onToggleCollapsed, onLongPress = null)
                        .semantics { contentDescription = collapseLabel },
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                        ) {
                            Icon(Icons.Outlined.HelpOutline, null, Modifier.size(13.dp), colors.foregroundMuted)
                            Text(stringResource(R.string.b23t_input_needed), style = PendingBadgeStyle, color = colors.foregroundMuted)
                        }
                        Text(stringResource(R.string.b23t_input_title), style = PendingTitleStyle, color = colors.foreground)
                    }
                    Box(
                        Modifier.size(32.dp).background(colors.groupedCard, CircleShape),
                        contentAlignment = Alignment.Center,
                    ) {
                        Icon(Icons.Rounded.KeyboardArrowDown, null, Modifier.size(16.dp), colors.foregroundTertiary)
                    }
                }
                onStop?.let { StopPill(enabled = canOperateThread, onClick = it) }
            }
            Column(
                modifier = Modifier.weight(1f, fill = false).endCaptureOnRemoval(request.requestId).verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                if (!canRespond) {
                    Text(
                        stringResource(R.string.b23t_input_process_gone),
                        style = PendingBodyStyle,
                        color = colors.foregroundMuted,
                    )
                }
                request.questions.forEach { question ->
                    QuestionBlock(question, drafts, disabled, onSelectOption, onChangeCustomAnswer, attachmentControl)
                }
            }
            val confirmSecretSubmit = remember(request.requestId) { androidx.compose.runtime.mutableStateOf(false) }
            val hasSecretInAnswers = request.questions.any { q ->
                si.goat.mobile.features.secrets.ComposerSecretScanner.detect(drafts.customAnswer(q.id)).isNotEmpty()
            }
            if (confirmSecretSubmit.value) {
                val isKo = ComposerCopy.isKorean()
                androidx.compose.material3.AlertDialog(
                    onDismissRequest = { confirmSecretSubmit.value = false },
                    containerColor = colors.card,
                    titleContentColor = colors.foreground,
                    textContentColor = colors.foreground,
                    title = { Text(if (isKo) "답변에 비밀 키가 포함되어 있습니다" else "Secret key detected in answer") },
                    text = {
                        Text(
                            if (isKo) {
                                "제출하기 전에 감지된 API 키나 토큰을 숨길 수 있습니다."
                            } else {
                                "You can remove detected API keys or tokens before submitting."
                            },
                        )
                    },
                    confirmButton = {
                        TextButton(onClick = {
                            request.questions.forEach { q ->
                                val raw = drafts.customAnswer(q.id)
                                if (si.goat.mobile.features.secrets.ComposerSecretScanner.detect(raw).isNotEmpty()) {
                                    onChangeCustomAnswer(q.id, si.goat.mobile.features.secrets.ComposerSecretScanner.redactDetected(raw))
                                }
                            }
                            confirmSecretSubmit.value = false
                        }) {
                            Text(if (isKo) "키 숨기기" else "Hide key")
                        }
                    },
                    dismissButton = {
                        TextButton(onClick = {
                            confirmSecretSubmit.value = false
                            onSubmit()
                        }) {
                            Text(if (isKo) "그대로 보내기" else "Send anyway", color = colors.danger)
                        }
                    },
                )
            }
            PendingActionButton(
                label = stringResource(R.string.b23t_input_submit),
                primary = canSubmit,
                enabled = canOperateThread && !disabled && canSubmit,
                onClick = {
                    if (hasSecretInAnswers) confirmSecretSubmit.value = true else onSubmit()
                },
                fullWidth = true,
                maxLines = 2,
            )
            if (request.dismissible) {
                TextButton(onClick = onDismiss, enabled = canOperateThread && !responding, modifier = Modifier.fillMaxWidth()) {
                    Text(stringResource(R.string.b23t_input_dismiss), color = colors.foreground)
                }
            }
            if (!canOperateThread) {
                Text(stringResource(R.string.b23t_input_read_only), style = PendingNoteStyle, color = colors.foregroundTertiary)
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
    attachmentControl: (@Composable (String, Boolean, @Composable () -> Unit) -> Unit)?,
) {
    val colors = GoatTheme.colors
    val selected = drafts.selectedValues(question.id)
    Column(Modifier.padding(top = 4.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        if (question.header.isNotBlank()) Text(question.header, style = PendingBadgeStyle, color = colors.foregroundMuted)
        RichMarkdownDocument(markdown = question.question)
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
                    option.preview?.takeIf { it.isNotBlank() }?.let { RichMarkdownDocument(markdown = it) }
                    option.description?.takeIf { it != option.label }?.let {
                        Text(it, style = PendingBodyStyle, color = colors.foregroundMuted)
                    }
                }
                if (isSelected) Icon(Icons.Rounded.CheckCircle, null, tint = colors.primary, modifier = Modifier.size(18.dp))
            }
        }
        if (question.allowCustomAnswer) {
            val content: @Composable () -> Unit = {
                CustomAnswerField(
                    questionId = question.id,
                    value = drafts.customAnswer(question.id),
                    enabled = !disabled,
                    onValueChange = { onChangeCustomAnswer(question.id, it) },
                )
            }
            if (attachmentControl != null) attachmentControl(question.id, !disabled, content) else content()
        }
    }
}

/** RN `CustomAnswerInput.tsx:30-40`: "Or type a custom answer", multi-line (A4 look row 23). */
@Composable
private fun CustomAnswerField(questionId: String, value: String, enabled: Boolean, onValueChange: (String) -> Unit) {
    val sync = remember(questionId) { ComposerTextFieldSynchronizer(value) }
    val reconciled = sync.previewExternal(value)
    SideEffect { sync.commitExternal(value) }
    val hasSecret = remember(reconciled.text) { si.goat.mobile.features.secrets.ComposerSecretScanner.detect(reconciled.text).isNotEmpty() }
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        GoatTextField(
            value = reconciled,
            onValueChange = { next -> sync.onLocalChange(next)?.let(onValueChange) },
            placeholder = stringResource(R.string.b23t_input_custom),
            enabled = enabled,
            singleLine = false,
            minLines = 2,
        )
        if (hasSecret) {
            val isKo = ComposerCopy.isKorean()
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = if (isKo) "답변에 비밀 키가 포함되어 있습니다." else "Secret key detected in answer.",
                    style = PendingNoteStyle,
                    color = GoatTheme.colors.warning,
                    modifier = Modifier.weight(1f),
                )
                Text(
                    text = if (isKo) "키 숨기기" else "Hide key",
                    style = PendingNoteStyle.copy(fontWeight = FontWeight.Medium),
                    color = GoatTheme.colors.focus,
                    modifier = Modifier
                        .clickable(enabled = enabled, role = Role.Button) {
                            onValueChange(si.goat.mobile.features.secrets.ComposerSecretScanner.redactDetected(reconciled.text))
                        }
                        .padding(horizontal = 6.dp, vertical = 4.dp),
                )
            }
        }
    }
}

/** RN `ControlPill` danger "Stop", 44 square (`PendingUserInputCard.tsx:105-114`). */
@Composable
private fun StopPill(enabled: Boolean, onClick: () -> Unit) {
    val colors = GoatTheme.colors
    val label = stringResource(R.string.composer_stop)
    Box(
        modifier = Modifier
            .padding(start = 8.dp)
            .size(44.dp)
            .clip(CircleShape)
            .background(colors.dangerSurface, CircleShape)
            .workLogPressable(onTap = if (enabled) onClick else null, onLongPress = null)
            .semantics { contentDescription = label },
        contentAlignment = Alignment.Center,
    ) {
        Icon(Icons.Rounded.Stop, null, tint = colors.danger, modifier = Modifier.size(18.dp))
    }
}
