package si.goat.mobile.features.threads.detail

import androidx.compose.ui.text.TextRange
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
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatFormSheetBack
import si.goat.mobile.designsystem.components.GoatModalSheet
import si.goat.mobile.designsystem.components.GoatPillButton
import si.goat.mobile.designsystem.components.GoatPrimaryButton
import si.goat.mobile.designsystem.components.GoatSwitchRow
import si.goat.mobile.designsystem.components.rememberGoatFormSheet
import si.goat.mobile.designsystem.components.requestFocusWhenShown
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatType
import si.goat.mobile.features.quotes.GoatQuoteBlock
import si.goat.mobile.features.quotes.GoatQuoteStyle
import si.goat.mobile.features.threads.composer.rememberMentionLabels

private val FieldRadius = 12.dp
private val FieldMinHeight = 120.dp
private val FieldMaxHeight = 260.dp

/** Edits an earlier message and sends it as a new branch. A refusal stays here, beside the typed text. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun ThreadBranchEditSheet(controls: ThreadBranchController) {
    val edit = controls.edit ?: return
    val state by controls.state.collectAsStateWithLifecycle()
    val form = rememberGoatFormSheet(isDirty = edit.hasEdits, isBusy = state.isMutating, onClose = controls::cancelEdit)
    GoatModalSheet(
        onDismissRequest = controls::cancelEdit,
        sheetState = form.state,
        properties = form.properties,
        title = stringResource(R.string.b23_branch_edit),
        onClose = form.close,
        closeEnabled = !state.isMutating,
    ) {
        GoatFormSheetBack(form)
        ThreadBranchEditContent(
            edit = edit, state = state, canSend = controls.canSend(state, edit), isReplaced = controls.isReplaced(state, edit),
            onDraft = controls::updateDraft,
            onRestoresFiles = controls::setRestoresFiles, onCancel = form.close, onSend = controls::sendEdit,
        )
    }
}

@Composable
internal fun ThreadBranchEditContent(
    edit: ThreadBranchEdit,
    state: ThreadBranchUiState,
    canSend: Boolean,
    isReplaced: Boolean,
    onDraft: (TextFieldValue) -> Unit,
    onRestoresFiles: (Boolean) -> Unit,
    onCancel: () -> Unit,
    onSend: () -> Unit,
) {
    val colors = GoatTheme.colors
    val isSending = state.isMutating
    Column(
        modifier = Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(bottom = 16.dp).testTag("thread-branch-edit"),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        edit.quote?.let {
            GoatQuoteBlock(it.authorLabel, it.excerpt, GoatQuoteStyle.SENT, Modifier.padding(horizontal = GoatLayout.ScreenHorizontalPadding))
        }
        BranchDraftField(edit.draft, enabled = !isSending, onDraft = onDraft)
        val hasSecretInBranchDraft = remember(edit.draft.text) {
            si.goat.mobile.features.secrets.ComposerSecretScanner.detect(edit.draft.text).isNotEmpty()
        }
        if (hasSecretInBranchDraft) {
            val isKo = ComposerCopy.isKorean()
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = GoatLayout.ScreenHorizontalPadding),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = if (isKo) "메시지에 비밀 키가 포함되어 있습니다." else "Secret key detected in message.",
                    style = GoatType.Caption,
                    color = colors.warning,
                    modifier = Modifier.weight(1f),
                )
                Text(
                    text = if (isKo) "키 숨기기" else "Hide key",
                    style = GoatType.Caption.copy(fontWeight = androidx.compose.ui.text.font.FontWeight.Medium),
                    color = colors.focus,
                    modifier = Modifier
                        .clickable(enabled = !isSending, role = androidx.compose.ui.semantics.Role.Button) {
                            val cleaned = si.goat.mobile.features.secrets.ComposerSecretScanner.redactDetected(edit.draft.text)
                            onDraft(TextFieldValue(cleaned, TextRange(cleaned.length)))
                        }
                        .padding(horizontal = 6.dp, vertical = 4.dp),
                )
            }
        }
        Box(Modifier.padding(horizontal = GoatLayout.ScreenHorizontalPadding)) { si.goat.mobile.features.secrets.SentSecretChips(edit.secretNames) }
        // Stays while it is on, so losing the computer never turns a file restore into a plain send.
        if (edit.checkpointTurn != null && (state.availability.canRestoreFiles || edit.restoresFiles)) {
            GoatSwitchRow(
                title = stringResource(R.string.b23_branch_restore_files), checked = edit.restoresFiles, onCheckedChange = onRestoresFiles,
                subtitle = planText(edit), enabled = !isSending,
            )
            (edit.plan as? ThreadBranchFilePlan.Ready)?.takeIf { edit.restoresFiles && it.files.isNotEmpty() }?.let { ThreadRestoreFileList(it.files) }
        }
        Column(Modifier.padding(horizontal = GoatLayout.ScreenHorizontalPadding), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            val refused = (edit.plan as? ThreadBranchFilePlan.Refused)?.let { stringResource(R.string.b23_branch_plan_refused, it.message) }
            (edit.error ?: refused)?.let { problem ->
                Text(problem, style = GoatType.Caption, color = colors.danger, modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite })
            }
            when {
                isSending -> Unit
                isReplaced -> Text(stringResource(R.string.b23_branch_already_replaced), style = GoatType.Caption, color = colors.foreground)
                state.isRunning -> Text(stringResource(R.string.b23_branch_turn_running), style = GoatType.Caption, color = colors.foreground)
                !state.showsControls -> Text(stringResource(R.string.b23_branch_unavailable), style = GoatType.Caption, color = colors.foreground)
            }
            Text(
                stringResource(if (edit.restoresFiles) R.string.b23_branch_notice_files else R.string.b23_branch_notice),
                style = GoatType.Caption, color = colors.foregroundMuted,
            )
            val confirmSecretResend = remember(edit.checkpointTurn) { androidx.compose.runtime.mutableStateOf(false) }
            if (confirmSecretResend.value) {
                val isKo = ComposerCopy.isKorean()
                androidx.compose.material3.AlertDialog(
                    onDismissRequest = { confirmSecretResend.value = false },
                    containerColor = colors.card,
                    titleContentColor = colors.foreground,
                    textContentColor = colors.foreground,
                    title = { Text(if (isKo) "메시지에 비밀 키가 포함되어 있습니다" else "Secret key detected in message") },
                    text = {
                        Text(
                            if (isKo) {
                                "다시 보내기 전에 감지된 API 키나 토큰을 숨길 수 있습니다."
                            } else {
                                "You can remove detected API keys or tokens before resending."
                            },
                        )
                    },
                    confirmButton = {
                        androidx.compose.material3.TextButton(onClick = {
                            val cleaned = si.goat.mobile.features.secrets.ComposerSecretScanner.redactDetected(edit.draft.text)
                            onDraft(TextFieldValue(cleaned, TextRange(cleaned.length)))
                            confirmSecretResend.value = false
                        }) {
                            Text(if (isKo) "키 숨기기" else "Hide key")
                        }
                    },
                    dismissButton = {
                        androidx.compose.material3.TextButton(onClick = {
                            confirmSecretResend.value = false
                            onSend()
                        }) {
                            Text(if (isKo) "그대로 보내기" else "Send anyway", color = colors.danger)
                        }
                    },
                )
            }
            Row(
                modifier = Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End),
            ) {
                GoatPillButton(text = stringResource(R.string.b23_branch_cancel), onClick = onCancel, enabled = !isSending)
                GoatPrimaryButton(
                    text = stringResource(
                        when {
                            isSending -> R.string.b23_branch_sending
                            edit.restoresFiles -> R.string.b23_branch_restore_and_resend
                            else -> R.string.b23_branch_resend
                        },
                    ),
                    onClick = {
                        if (hasSecretInBranchDraft) confirmSecretResend.value = true else onSend()
                    },
                    enabled = canSend,
                )
            }
        }
    }
}

@Composable
private fun BranchDraftField(draft: TextFieldValue, enabled: Boolean, onDraft: (TextFieldValue) -> Unit) {
    val colors = GoatTheme.colors
    val shape = RoundedCornerShape(FieldRadius)
    val focus = remember { FocusRequester() }
    val label = stringResource(R.string.b23_branch_placeholder)
    LaunchedEffect(focus) { focus.requestFocusWhenShown() }
    val parts = remember(draft.text) { ThreadMentionDraft.of(draft.text) }
    if (parts.hasChips) ThreadMentionChipRow(parts, enabled = enabled, onChange = { onDraft(TextFieldValue(it, TextRange(parts.body.length))) })
    BasicTextField(
        value = parts.shownIn(draft), onValueChange = { onDraft(parts.withBody(it)) }, enabled = enabled,
        textStyle = GoatType.Body.copy(color = colors.foreground), cursorBrush = SolidColor(colors.foreground),
        visualTransformation = rememberMentionLabels(),
        modifier = Modifier
            .padding(horizontal = GoatLayout.ScreenHorizontalPadding)
            .fillMaxWidth()
            .heightIn(min = FieldMinHeight, max = FieldMaxHeight)
            .background(colors.groupedCard, shape)
            .border(GoatLayout.BorderWidth, colors.border, shape)
            .padding(12.dp)
            .focusRequester(focus),
        decorationBox = { field ->
            Box {
                if (parts.body.isEmpty()) Text(label, style = GoatType.Body, color = colors.foregroundMuted)
                field()
            }
        },
    )
}

/** What the restore will do, so nobody overwrites files without seeing how many. */
@Composable
private fun planText(edit: ThreadBranchEdit): String? = when (val plan = edit.plan) {
    null, is ThreadBranchFilePlan.Refused -> null
    ThreadBranchFilePlan.Loading -> stringResource(R.string.b23_branch_plan_loading)
    is ThreadBranchFilePlan.Ready -> listOfNotNull(
        if (edit.isPlanRenewed) stringResource(R.string.b23_branch_plan_renewed) else null,
        if (plan.created + plan.modified + plan.deleted == 0) stringResource(R.string.b23_branch_plan_none)
        else stringResource(R.string.b23_branch_plan_summary, plan.created, plan.modified, plan.deleted),
        if (plan.editedOutside > 0) stringResource(R.string.b23_branch_plan_overwrites, plan.editedOutside) else null,
    ).joinToString("\n")
}
