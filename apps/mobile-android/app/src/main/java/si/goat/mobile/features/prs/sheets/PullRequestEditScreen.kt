package si.goat.mobile.features.prs.sheets

import androidx.compose.foundation.text.KeyboardActions
import si.goat.mobile.designsystem.components.GoatSelectionContainer
import si.goat.mobile.features.prs.ui.rememberRetained
import si.goat.mobile.features.prs.ui.retainedKey
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.unit.dp
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.prs.data.PullRequestActor
import si.goat.mobile.features.prs.data.PullRequestEditComment
import si.goat.mobile.features.prs.data.PullRequestEditField
import si.goat.mobile.features.prs.data.PullRequestTarget
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.l10n.appCopy

/**
 * Edit sheet for change request title, description, or comment.
 * Port of `apps/mobile/src/features/pull-requests/PullRequestEditScreen.tsx:31-182` (Android formSheet at 0.75).
 */
@Composable
internal fun PullRequestEditScreen(
    coreClient: GoatCoreClient,
    target: PullRequestTarget,
    field: PullRequestEditField,
    comment: PullRequestEditComment?,
) {
    val navigator = LocalGoatNavigator.current
    val scope = rememberCoroutineScope()
    val holder = rememberRetained(retainedKey("PullRequestEditStateHolder", coreClient, target, field, comment)) { retainedScope ->
        PullRequestEditStateHolder(
            coreClient = coreClient,
            target = target,
            field = field,
            comment = comment,
            scope = retainedScope,
            onDismiss = { navigator.goBack() },
        )
    }
    val mentions = rememberRetained(retainedKey("PullRequestMentionsStateHolder", coreClient, target)) { retainedScope ->
        PullRequestMentionsStateHolder(
            coreClient = coreClient,
            environmentId = target.environmentId,
            projectId = target.projectId,
            repository = target.repository,
            host = target.host,
            scope = retainedScope,
        )
    }

    val state by holder.uiState.collectAsStateWithLifecycle()
    val mentionState by mentions.uiState.collectAsStateWithLifecycle()

    PullRequestEditSheetBody(
        state = state,
        mentionState = mentionState,
        onClose = { navigator.goBack() },
        onValueChange = { tfv ->
            holder.updateValue(tfv.text)
            val supportsMentions = state.field != PullRequestEditField.TITLE &&
                state.detail?.capabilities?.mentions == true
            mentions.update(
                text = tfv.text,
                cursor = tfv.selection.start,
                mentionsSupported = supportsMentions,
                changeRequestUrl = state.detail?.url,
                selectionCollapsed = tfv.selection.collapsed,
            )
        },
        onBlurInput = mentions::onBlur,
        onSelectMention = { actor ->
            mentions.select(actor)?.let { (nextText, nextCursor) ->
                holder.updateValue(nextText)
                TextFieldValue(text = nextText, selection = TextRange(nextCursor))
            }
        },
        onSave = holder::save,
    )
}

@Composable
internal fun PullRequestEditSheetBody(
    state: PullRequestEditUiState,
    mentionState: PullRequestMentionsUiState,
    onClose: () -> Unit,
    onValueChange: (TextFieldValue) -> Unit,
    onBlurInput: () -> Unit,
    onSelectMention: (PullRequestActor) -> TextFieldValue?,
    onSave: () -> Unit,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    var fieldValue by remember { mutableStateOf(TextFieldValue(state.value, TextRange(state.value.length))) }
    LaunchedEffect(state.value) {
        if (fieldValue.text != state.value) {
            val cursor = fieldValue.selection.start.coerceIn(0, state.value.length)
            fieldValue = TextFieldValue(text = state.value, selection = TextRange(cursor))
        }
    }

    val isTitle = state.field == PullRequestEditField.TITLE
    PullRequestSheetContent(
        title = state.title,
        subtitle = state.subtitle,
        onClose = onClose,
        busy = state.busy,
        dirty = !state.unchanged,
        footer = {
            PullRequestPrimaryButton(
                label = if (state.busy) tr("Saving…") else tr("Save"),
                enabled = state.canSave,
                loading = state.busy,
                onClick = onSave,
            )
        },
    ) {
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
                onValueChange(next)
            },
            placeholder = state.placeholder,
            accessibilityLabel = state.accessibilityLabel,
            enabled = !state.busy && state.original != null,
            singleLine = isTitle,
            minHeight = if (isTitle) 48.dp else 192.dp,
            maxLength = state.maxLength,
            onBlur = onBlurInput,
            keyboardOptions = if (isTitle) KeyboardOptions(imeAction = ImeAction.Done) else KeyboardOptions.Default,
            keyboardActions = if (isTitle) KeyboardActions(onDone = { onSave() }) else KeyboardActions.Default,
        )
        state.readOnlyReason?.let { reason ->
            Text(
                text = tr.message(reason),
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
            )
        }
        val errorText = state.saveError ?: state.loadError
        if (errorText != null) {
            GoatSelectionContainer {
                Text(
                    text = tr.message(errorText),
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.danger,
                )
            }
        }
    }
}
