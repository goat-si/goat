package si.goat.mobile.features.prs.sheets

import androidx.compose.foundation.background
import si.goat.mobile.designsystem.components.GoatSelectionContainer
import si.goat.mobile.features.prs.ui.rememberRetained
import si.goat.mobile.features.prs.ui.retainedKey
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.prs.data.PullRequestActor
import si.goat.mobile.features.prs.data.PullRequestReviewDraftStore
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.l10n.appCopy

/**
 * Full-screen modal for composing or editing an inline diff review comment draft.
 * Port of `apps/mobile/src/features/pull-requests/PullRequestInlineCommentScreen.tsx:31-175`
 * (full-screen modal on Android, `Stack.tsx:786-796`).
 */
@Composable
internal fun PullRequestInlineCommentScreen(
    coreClient: GoatCoreClient,
    drafts: PullRequestReviewDraftStore,
    params: PullRequestInlineCommentArgs,
) {
    val navigator = LocalGoatNavigator.current
    val scope = rememberCoroutineScope()
    val holder = rememberRetained(retainedKey("PullRequestInlineCommentStateHolder", coreClient, drafts, params)) { retainedScope ->
        PullRequestInlineCommentStateHolder(
            coreClient = coreClient,
            drafts = drafts,
            params = params,
            scope = retainedScope,
            ioDispatcher = Dispatchers.IO,
            onDismiss = { navigator.goBack() },
        )
    }
    val mentions = rememberRetained(retainedKey("PullRequestMentionsStateHolder", coreClient, params.target)) { retainedScope ->
        PullRequestMentionsStateHolder(
            coreClient = coreClient,
            environmentId = params.target.environmentId,
            projectId = params.target.projectId,
            repository = params.target.repository,
            host = params.target.host,
            scope = retainedScope,
        )
    }

    val state by holder.uiState.collectAsStateWithLifecycle()
    val mentionState by mentions.uiState.collectAsStateWithLifecycle()

    PullRequestInlineCommentBody(
        state = state,
        mentionState = mentionState,
        onClose = { navigator.goBack() },
        onBodyChange = { tfv ->
            holder.updateBody(tfv.text)
            mentions.update(
                text = tfv.text,
                cursor = tfv.selection.start,
                mentionsSupported = state.detail?.capabilities?.mentions == true,
                changeRequestUrl = state.detail?.url,
                selectionCollapsed = tfv.selection.collapsed,
            )
        },
        onBlurInput = mentions::onBlur,
        onSelectMention = { actor ->
            mentions.select(actor)?.let { (nextText, nextCursor) ->
                holder.updateBody(nextText)
                TextFieldValue(text = nextText, selection = TextRange(nextCursor))
            }
        },
        onSave = holder::save,
        onDeleteDraft = holder::deleteDraft,
    )
}

@Composable
internal fun PullRequestInlineCommentBody(
    state: PullRequestInlineCommentUiState,
    mentionState: PullRequestMentionsUiState,
    onClose: () -> Unit,
    onBodyChange: (TextFieldValue) -> Unit,
    onBlurInput: () -> Unit,
    onSelectMention: (PullRequestActor) -> TextFieldValue?,
    onSave: () -> Unit,
    onDeleteDraft: () -> Unit,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    var fieldValue by remember { mutableStateOf(TextFieldValue(state.body, TextRange(state.body.length))) }
    var confirmDelete by remember { mutableStateOf(false) }

    LaunchedEffect(state.body) {
        if (fieldValue.text != state.body) {
            val cursor = fieldValue.selection.start.coerceIn(0, state.body.length)
            fieldValue = TextFieldValue(text = state.body, selection = TextRange(cursor))
        }
    }

    PullRequestSheetContent(
        title = state.title,
        subtitle = state.subtitle,
        onClose = onClose,
        busy = state.busy,
        dirty = state.unsaved,
        fullScreen = true,
        footer = {
            PullRequestPrimaryButton(
                label = if (state.busy) tr("Saving…") else tr("Save draft"),
                enabled = state.canSave,
                loading = state.busy,
                onClick = onSave,
            )
        },
    ) {
        // Code line context card (`PullRequestInlineCommentScreen.tsx:114-119`).
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .clip(RoundedCornerShape(20.dp))
                .background(colors.groupedCard)
                .padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(
                text = state.params.path,
                style = GoatTokens.MonoStyle,
                color = colors.foregroundMuted,
            )
            GoatSelectionContainer {
                Text(
                    text = state.params.code,
                    style = GoatTokens.MonoStyle,
                    color = colors.foreground,
                )
            }
        }

        PullRequestMentionSuggestions(
            state = mentionState,
            onSelect = { actor ->
                onSelectMention(actor)?.let { updated -> fieldValue = updated }
            },
        )

        PullRequestFormTextField(
            value = fieldValue,
            onValueChange = { next ->
                fieldValue = next
                onBodyChange(next)
            },
            placeholder = tr("Write feedback on this line…"),
            accessibilityLabel = tr("Inline review comment"),
            enabled = state.draftReady && !state.busy,
            singleLine = false,
            minHeight = 128.dp,
            maxLength = 65_536,
            onBlur = onBlurInput,
        )

        Text(
            text = tr("Saved comments are private until you submit your review."),
            style = MaterialTheme.typography.bodySmall,
            color = colors.foregroundMuted,
        )

        if (state.stale) {
            Text(
                text = tr("The branch changed. Return to the current diff and select the line again."),
                style = MaterialTheme.typography.bodyMedium,
                color = colors.danger,
            )
        }

        val errorText = state.draftError ?: state.loadError
        if (errorText != null) {
            GoatSelectionContainer {
                Text(
                    text = tr.message(errorText),
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.danger,
                )
            }
        }

        if (state.isEditing) {
            TextButton(
                onClick = { confirmDelete = true },
                enabled = !state.busy,
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = GoatTokens.MinTouchTarget),
            ) {
                Text(
                    text = tr("Delete draft"),
                    style = MaterialTheme.typography.labelLarge,
                    color = colors.danger,
                )
            }
        }
    }

    if (confirmDelete) {
        AlertDialog(
            onDismissRequest = { confirmDelete = false },
            containerColor = colors.card,
            title = {
                Text(
                    text = tr("Delete this draft?"),
                    style = MaterialTheme.typography.titleMedium,
                    color = colors.foreground,
                )
            },
            text = {
                Text(
                    text = tr("Your other review comments will be kept."),
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                )
            },
            dismissButton = {
                TextButton(onClick = { confirmDelete = false }) {
                    Text(
                        text = tr("Cancel"),
                        style = MaterialTheme.typography.labelLarge,
                        color = colors.foreground,
                    )
                }
            },
            confirmButton = {
                TextButton(
                    onClick = {
                        confirmDelete = false
                        onDeleteDraft()
                    },
                ) {
                    Text(
                        text = tr("Delete"),
                        style = MaterialTheme.typography.labelLarge,
                        color = colors.danger,
                    )
                }
            },
        )
    }
}
