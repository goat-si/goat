package si.goat.mobile.features.prs.sheets

import androidx.compose.foundation.background
import si.goat.mobile.designsystem.components.GoatSelectionContainer
import si.goat.mobile.features.prs.ui.rememberRetained
import si.goat.mobile.features.prs.ui.retainedKey
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import kotlinx.coroutines.Dispatchers
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.prs.data.PendingReviewComment
import si.goat.mobile.features.prs.data.PullRequestReviewDraftStore
import si.goat.mobile.features.prs.data.PullRequestReviewMode
import si.goat.mobile.features.prs.data.PullRequestRoutes
import si.goat.mobile.features.prs.data.PullRequestTarget
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteParams
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.l10n.appCopy

/**
 * Review and comment submission sheet.
 * Port of `apps/mobile/src/features/pull-requests/PullRequestReviewSheet.tsx:62-272` (Android formSheet at 0.75).
 */
@Composable
internal fun PullRequestReviewScreen(
    coreClient: GoatCoreClient,
    drafts: PullRequestReviewDraftStore,
    target: PullRequestTarget,
    mode: PullRequestReviewMode,
) {
    val navigator = LocalGoatNavigator.current
    val scope = rememberCoroutineScope()
    val holder = rememberRetained(retainedKey("PullRequestReviewStateHolder", coreClient, drafts, target, mode)) { retainedScope ->
        PullRequestReviewStateHolder(
            coreClient = coreClient,
            drafts = drafts,
            target = target,
            mode = mode,
            scope = retainedScope,
            ioDispatcher = Dispatchers.IO,
            onDismiss = { navigator.goBack() },
            persistScope = PullRequestDraftSaves.scope,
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
    val lifecycleOwner = LocalLifecycleOwner.current
    DisposableEffect(lifecycleOwner, holder) {
        val observer = LifecycleEventObserver { _, event ->
            if (event == Lifecycle.Event.ON_STOP) {
                holder.flushDrafts()
            }
        }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose {
            lifecycleOwner.lifecycle.removeObserver(observer)
            holder.flushDrafts()
        }
    }

    val state by holder.uiState.collectAsStateWithLifecycle()
    val mentionState by mentions.uiState.collectAsStateWithLifecycle()

    PullRequestReviewSheetBody(
        state = state,
        mentionState = mentionState,
        onClose = { navigator.goBack() },
        onSelectVerdict = holder::selectVerdict,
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
        onSubmit = holder::submit,
        resolvePendingRoute = { draft, outdated ->
            val route = pendingCommentRoute(target, draft, outdated)
            if (navigator.canDraw(route)) route else null
        },
        onOpenPendingRoute = { route -> navigator.replace(route) },
    )
}

internal fun pendingCommentRoute(
    target: PullRequestTarget,
    draft: PendingReviewComment,
    outdated: Boolean,
): GoatRoute = if (outdated) {
    val base = PullRequestRoutes.file(target, draft.path)
    base.copy(params = GoatRouteParams(base.params.values + ("draftId" to draft.id)))
} else {
    PullRequestRoutes.inlineComment(
        target = target,
        path = draft.path,
        position = draft.position,
        headSha = draft.headSha,
        code = draft.code,
        oldPath = draft.oldPath,
        draftId = draft.id,
    )
}

@Composable
internal fun PullRequestReviewSheetBody(
    state: PullRequestReviewUiState,
    mentionState: PullRequestMentionsUiState,
    onClose: () -> Unit,
    onSelectVerdict: (si.goat.mobile.features.prs.data.PullRequestReviewVerdict) -> Unit,
    onBodyChange: (TextFieldValue) -> Unit,
    onBlurInput: () -> Unit,
    onSelectMention: (si.goat.mobile.features.prs.data.PullRequestActor) -> TextFieldValue?,
    onSubmit: () -> Unit,
    resolvePendingRoute: (PendingReviewComment, Boolean) -> GoatRoute?,
    onOpenPendingRoute: (GoatRoute) -> Unit,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    var fieldValue by remember { mutableStateOf(TextFieldValue(state.body, TextRange(state.body.length))) }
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
        footer = {
            PullRequestPrimaryButton(
                label = state.submitLabel,
                enabled = state.submitEnabled,
                loading = state.busy,
                onClick = onSubmit,
            )
        },
    ) {
        if (state.reviewing && state.offeredVerdicts.size > 1) {
            val options = REVIEW_VERDICT_ORDER.filter { (verdict, _) -> verdict in state.offeredVerdicts }
            PullRequestCapsuleSegmentedControl(
                options = options,
                selected = state.selectedVerdict ?: options.first().first,
                enabled = !state.busy,
                onSelect = onSelectVerdict,
            )
        }

        Text(
            text = if (state.reviewing) tr("Summary") else tr("Comment"),
            style = MaterialTheme.typography.bodySmall,
            color = colors.foregroundMuted,
            modifier = Modifier.padding(horizontal = 4.dp),
        )

        PullRequestMentionSuggestions(
            state = mentionState,
            onSelect = { actor ->
                onSelectMention(actor)?.let { updated -> fieldValue = updated }
            },
        )

        val placeholder = when {
            !state.reviewing -> tr("Write a comment…")
            state.summaryRequired -> tr("Summary required to request changes…")
            else -> tr("Summarize your review…")
        }
        PullRequestFormTextField(
            value = fieldValue,
            onValueChange = { next ->
                fieldValue = next
                onBodyChange(next)
            },
            placeholder = placeholder,
            accessibilityLabel = if (state.reviewing) tr("Review summary") else tr("Comment"),
            enabled = state.draftReady && !state.busy,
            singleLine = false,
            minHeight = 144.dp,
            maxLength = 65_536,
            onBlur = onBlurInput,
        )

        if (state.reviewing && state.pendingComments.isNotEmpty()) {
            val count = state.pendingComments.size
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(
                    text = tr("$count pending line ${if (count == 1) "comment" else "comments"}"),
                    style = MaterialTheme.typography.bodyMedium.copy(fontWeight = FontWeight.Medium),
                    color = colors.foreground,
                )
                state.pendingComments.forEach { comment ->
                    val outdated = comment.headSha != state.detail?.headSha
                    val destination = resolvePendingRoute(comment, outdated)
                    val hint = when {
                        outdated && destination != null -> tr("Branch changed · Tap to choose a new line")
                        outdated -> tr("Branch changed")
                        destination != null -> tr("Tap to edit")
                        else -> null
                    }
                    Column(
                        modifier = Modifier
                            .fillMaxWidth()
                            .clip(RoundedCornerShape(20.dp))
                            .background(colors.groupedCard)
                            .then(
                                if (destination != null) {
                                    Modifier.clickable(enabled = !state.busy, role = Role.Button) {
                                        onOpenPendingRoute(destination)
                                    }
                                } else {
                                    Modifier
                                },
                            )
                            .padding(16.dp),
                        verticalArrangement = Arrangement.spacedBy(4.dp),
                    ) {
                        Text(
                            text = "${comment.path} · ${reviewPositionLabel(comment.position)}",
                            style = GoatTokens.MonoStyle,
                            color = colors.foregroundMuted,
                        )
                        Text(
                            text = comment.body,
                            style = MaterialTheme.typography.bodyMedium,
                            color = colors.foreground,
                            maxLines = 3,
                            overflow = TextOverflow.Ellipsis,
                        )
                        if (hint != null) {
                            Text(
                                text = tr(hint),
                                style = MaterialTheme.typography.bodySmall,
                                color = colors.foregroundMuted,
                            )
                        }
                    }
                }
            }
        }

        if (state.reviewing && state.stale) {
            Text(
                text = tr("The branch changed since you wrote a comment. Choose its current line before submitting."),
                style = MaterialTheme.typography.bodyMedium,
                color = colors.danger,
            )
        }
        if (state.reviewing && !state.canSubmitComments) {
            Text(
                text = tr("You can no longer submit line comments on this ${state.terminology.singular}. Your drafts are kept here."),
                style = MaterialTheme.typography.bodyMedium,
                color = colors.danger,
            )
        }
        val errorText = state.submitError ?: state.loadError ?: state.draftError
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
