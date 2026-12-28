package si.goat.mobile.features.artifacts

import androidx.compose.ui.text.AnnotatedString
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatFeedbackBanner
import si.goat.mobile.designsystem.components.GoatPrimaryButton
import si.goat.mobile.designsystem.components.GoatSecondaryButton
import si.goat.mobile.designsystem.components.GoatTextField
import si.goat.mobile.designsystem.components.GuardedClipboard
import si.goat.mobile.designsystem.components.rememberGuardedClipboard
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/** Edits the text of an artifact in place of its preview. */
@Composable
internal fun ArtifactEditor(draft: ArtifactDraft, controller: ArtifactsController, connected: Boolean, modifier: Modifier = Modifier) {
    val colors = GoatTheme.colors
    Column(modifier = modifier.fillMaxWidth().imePadding()) {
        Column(
            modifier = Modifier.weight(1f).fillMaxWidth().verticalScroll(rememberScrollState()).padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            draft.problem?.let { problem ->
                val text = when (problem) {
                    ArtifactDraftProblem.CONFLICT -> stringResource(R.string.b25_a4_art_conflict)
                    ArtifactDraftProblem.LATEST_FAILED -> stringResource(R.string.b25_a4_art_latest_failed)
                    ArtifactDraftProblem.TOO_LARGE -> stringResource(R.string.b25_a4_art_too_large)
                    ArtifactDraftProblem.SAVE_FAILED -> draft.message ?: stringResource(R.string.b25_a4_art_edit_failed)
                }
                GoatFeedbackBanner(message = text, isDanger = problem != ArtifactDraftProblem.CONFLICT)
            }
            draft.latest?.let { latest ->
                Text(
                    stringResource(R.string.b25_a4_art_latest, latest.version),
                    style = MaterialTheme.typography.labelLarge,
                    color = colors.foreground,
                )
                GuardedClipboard {
                    SelectionContainer {
                        Text(
                            latest.text,
                            style = GoatTokens.MonoStyle,
                            color = colors.foregroundMuted,
                            modifier = Modifier
                                .fillMaxWidth()
                                .heightIn(max = 200.dp)
                                .clip(RoundedCornerShape(12.dp))
                                .background(colors.groupedCard)
                                .verticalScroll(rememberScrollState())
                                .padding(12.dp),
                        )
                    }
                }
                GoatSecondaryButton(stringResource(R.string.b25_a4_art_use_latest), onClick = controller::useLatestText, fullWidth = true)
                GoatSecondaryButton(stringResource(R.string.b25_a4_art_keep_mine), onClick = controller::keepDraftText, fullWidth = true)
            }
            GuardedClipboard {
                GoatTextField(
                    value = draft.text,
                    onValueChange = controller::setDraftText,
                    placeholder = stringResource(R.string.b25_a4_art_edit),
                    enabled = !draft.saving,
                    singleLine = false,
                    minLines = 8,
                    monospace = true,
                    keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.None, autoCorrectEnabled = false),
                )
            }
        }
        Row(
            modifier = Modifier.fillMaxWidth().background(colors.screen).padding(horizontal = 16.dp, vertical = 10.dp),
            horizontalArrangement = Arrangement.spacedBy(10.dp, Alignment.End),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            GoatSecondaryButton(stringResource(R.string.action_cancel), onClick = controller::leaveEdit, enabled = !draft.saving)
            GoatPrimaryButton(
                stringResource(if (draft.saving) R.string.b25_a4_art_saving else R.string.action_save),
                onClick = { controller.saveDraft(connected) },
                enabled = draft.canSave && connected,
            )
        }
    }
    if (draft.confirmDiscard) {
        AlertDialog(
            onDismissRequest = controller::keepEditing,
            containerColor = colors.card,
            title = { Text(stringResource(R.string.b25_a4_art_discard_title), color = colors.foreground) },
            confirmButton = {
                TextButton(onClick = controller::discardDraft) { Text(stringResource(R.string.b25_a4_art_discard), color = colors.danger) }
            },
            dismissButton = {
                TextButton(onClick = controller::keepEditing) { Text(stringResource(R.string.b25_a4_art_keep_editing), color = colors.foreground) }
            },
        )
    }
}

/** Changed text of an artifact that no longer exists for this phone. Back keeps it, Discard drops it. */
@Composable
internal fun GoneArtifactText(text: String, onDiscard: () -> Unit) {
    val colors = GoatTheme.colors
    val clipboard = rememberGuardedClipboard()
    Column(modifier = Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        GoatFeedbackBanner(message = stringResource(R.string.b25_a4_art_gone), isDanger = true)
        GuardedClipboard {
            SelectionContainer(modifier = Modifier.weight(1f)) {
                Text(
                    text,
                    style = GoatTokens.MonoStyle,
                    color = colors.foreground,
                    modifier = Modifier.fillMaxWidth().verticalScroll(rememberScrollState()),
                )
            }
        }
        Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(10.dp, Alignment.End)) {
            GoatSecondaryButton(stringResource(R.string.b25_a4_art_discard), onClick = onDiscard, destructive = true)
            GoatPrimaryButton(stringResource(R.string.action_copy), onClick = { clipboard.setText(AnnotatedString(text)) })
        }
    }
}
