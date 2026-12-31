package si.goat.mobile.features.prs.sheets

import si.goat.mobile.designsystem.components.GoatSearchClearButton
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.runtime.setValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.foundation.clickable
import si.goat.mobile.designsystem.components.GoatSelectionContainer
import si.goat.mobile.features.prs.ui.rememberRetained
import si.goat.mobile.features.prs.ui.retainedKey
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.prs.data.PullRequestReviewerCandidate
import si.goat.mobile.features.prs.data.PullRequestReviewerKind
import si.goat.mobile.features.prs.data.PullRequestTarget
import si.goat.mobile.features.prs.ui.PullRequestEmptyState
import si.goat.mobile.features.prs.ui.PullRequestSheetHeader
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.l10n.appCopy

/**
 * Reviewer request / unrequest sheet.
 * Port of `apps/mobile/src/features/pull-requests/PullRequestReviewersScreen.tsx:120-396`
 * (Android formSheet at 0.75).
 */
@Composable
internal fun PullRequestReviewersScreen(
    coreClient: GoatCoreClient,
    target: PullRequestTarget,
) {
    val navigator = LocalGoatNavigator.current
    val scope = rememberCoroutineScope()
    val holder = rememberRetained(retainedKey("PullRequestReviewersStateHolder", coreClient, target)) { retainedScope ->
        PullRequestReviewersStateHolder(
            coreClient = coreClient,
            target = target,
            scope = retainedScope,
        )
    }
    val state by holder.uiState.collectAsStateWithLifecycle()

    PullRequestReviewersBody(
        state = state,
        onClose = { navigator.goBack() },
        onQueryChange = holder::updateQuery,
        onToggleReviewer = holder::toggleReviewer,
        onSubmitManual = holder::submitManualId,
        onRetry = holder::retry,
    )
}

@Composable
internal fun PullRequestReviewersBody(
    state: PullRequestReviewersUiState,
    onClose: () -> Unit,
    onQueryChange: (String) -> Unit,
    onToggleReviewer: (PullRequestReviewerCandidate) -> Unit,
    onSubmitManual: (Boolean) -> Unit,
    onRetry: () -> Unit,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    Column(Modifier.fillMaxWidth()) {
        PullRequestSheetHeader(
            title = tr("Request review"),
            subtitle = state.subtitle,
            onClose = onClose,
        )
        if (state.listCandidates) {
            LazyColumn(
                modifier = Modifier.fillMaxWidth(),
                contentPadding = PaddingValues(bottom = 24.dp),
            ) {
                item(key = "header") {
                    Column(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(horizontal = 16.dp, vertical = 16.dp),
                        verticalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        Text(
                            text = tr("Tap someone to request a review. Tap a requested reviewer to remove the request."),
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.foregroundMuted,
                        )
                        ReviewerSearchInput(
                            value = state.query,
                            onValueChange = onQueryChange,
                            placeholder = tr("Search reviewers"),
                            accessibilityLabel = tr("Search reviewers"),
                        )
                        if (!state.allowed && !state.detailLoading) {
                            Text(
                                text = tr("Requesting reviews requires write access and an open ${state.terminology.singular}."),
                                style = MaterialTheme.typography.bodySmall,
                                color = colors.foregroundMuted,
                            )
                        }
                        state.actionError?.let { err ->
                            GoatSelectionContainer {
                                Text(
                                    text = tr.message(err),
                                    style = MaterialTheme.typography.bodyMedium,
                                    color = colors.danger,
                                )
                            }
                        }
                    }
                }

                if (state.candidates.isEmpty()) {
                    item(key = "empty") {
                        if (state.isLoadingCandidates || state.searchPending) {
                            Box(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .padding(vertical = 32.dp),
                                contentAlignment = Alignment.Center,
                            ) {
                                CircularProgressIndicator(
                                    color = colors.foreground,
                                    strokeWidth = 2.dp,
                                    modifier = Modifier.size(24.dp),
                                )
                            }
                        } else {
                            val queryError = state.queryError
                            PullRequestEmptyState(
                                title = when {
                                    queryError != null -> tr("Couldn't load reviewers")
                                    state.query.trim().isNotEmpty() -> tr("No matching reviewers")
                                    else -> tr("No reviewers available")
                                },
                                detail = queryError ?: tr("Search people and teams with access to this repository."),
                                actionLabel = if (queryError != null) tr("Retry") else null,
                                onAction = if (queryError != null) onRetry else null,
                            )
                        }
                    }
                } else {
                    items(
                        items = state.candidates,
                        key = { reviewerKey(it.kind, it.id) },
                    ) { candidate ->
                        ReviewerCandidateRow(
                            item = candidate,
                            allowed = state.allowed,
                            pendingKey = state.pendingKey,
                            onClick = { onToggleReviewer(candidate) },
                        )
                    }
                }

                state.truncation?.let { truncation ->
                    item(key = "truncation") {
                        Text(
                            text = tr(reviewerTruncationLabel(truncation, state.searchError)),
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.foregroundMuted,
                            modifier = Modifier.padding(horizontal = 16.dp, vertical = 16.dp),
                        )
                    }
                }
            }
        } else {
            ManualReviewerFallback(
                state = state,
                onQueryChange = onQueryChange,
                onSubmitManual = onSubmitManual,
            )
        }
    }
}

@Composable
private fun ReviewerCandidateRow(
    item: PullRequestReviewerCandidate,
    allowed: Boolean,
    pendingKey: String?,
    onClick: () -> Unit,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    val rowKey = reviewerKey(item.kind, item.id)
    val enabled = allowed && pendingKey == null
    val description = when {
        item.isRequested && item.kind == PullRequestReviewerKind.TEAM ->
            tr("Remove review request from team ${item.login}")
        item.isRequested ->
            tr("Remove review request from ${item.login}")
        item.kind == PullRequestReviewerKind.TEAM ->
            tr("Request review from team ${item.login}")
        else ->
            tr("Request review from ${item.login}")
    }
    Column(Modifier.fillMaxWidth()) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = 64.dp)
                .alpha(if (enabled) 1f else 0.55f)
                .semantics(mergeDescendants = true) { contentDescription = description }
                .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
                .padding(horizontal = 16.dp, vertical = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            PullRequestSheetAvatar(login = item.login, size = 32.dp)
            Column(
                modifier = Modifier.weight(1f),
                verticalArrangement = Arrangement.spacedBy(2.dp),
            ) {
                Text(
                    text = item.name?.takeIf { it.isNotBlank() } ?: item.login,
                    style = MaterialTheme.typography.bodyMedium.copy(fontWeight = FontWeight.Medium),
                    color = colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                Text(
                    text = if (item.kind == PullRequestReviewerKind.TEAM) "${item.login} · Team" else item.login,
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            when {
                pendingKey == rowKey -> CircularProgressIndicator(
                    color = colors.foreground,
                    strokeWidth = 2.dp,
                    modifier = Modifier.size(18.dp),
                )
                item.isRequested -> Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Text(
                        text = tr("Requested"),
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                    )
                    Icon(
                        imageVector = Icons.Rounded.Check,
                        contentDescription = null,
                        tint = colors.foreground,
                        modifier = Modifier.size(16.dp),
                    )
                }
                else -> Icon(
                    imageVector = Icons.Rounded.Add,
                    contentDescription = null,
                    tint = colors.foregroundMuted,
                    modifier = Modifier.size(18.dp),
                )
            }
        }
        HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
    }
}

@Composable
private fun ManualReviewerFallback(
    state: PullRequestReviewersUiState,
    onQueryChange: (String) -> Unit,
    onSubmitManual: (Boolean) -> Unit,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .verticalScroll(rememberScrollState())
            .padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        if (state.detail == null) {
            if (state.detailLoading) {
                CircularProgressIndicator(
                    color = colors.foreground,
                    strokeWidth = 2.dp,
                    modifier = Modifier.size(24.dp),
                )
            } else {
                Text(
                    text = state.detailError ?: tr("Couldn't load this ${state.terminology.singular}."),
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.danger,
                )
            }
        } else {
            Text(
                text = tr("This provider accepts a reviewer ID but cannot list candidates."),
                style = MaterialTheme.typography.bodyMedium,
                color = colors.foregroundMuted,
            )
            ReviewerSearchInput(
                value = state.query,
                onValueChange = onQueryChange,
                placeholder = tr("Reviewer login or ID"),
                accessibilityLabel = tr("Reviewer ID"),
            )
            val canAct = state.allowed && state.query.trim().isNotEmpty() && state.pendingKey == null
            PullRequestPrimaryButton(
                label = tr("Request review"),
                enabled = canAct,
                loading = state.pendingKey != null,
                onClick = { onSubmitManual(true) },
            )
            TextButton(
                onClick = { onSubmitManual(false) },
                enabled = canAct,
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = GoatTokens.MinTouchTarget),
            ) {
                Text(
                    text = tr("Remove review request"),
                    style = MaterialTheme.typography.labelLarge,
                    color = if (canAct) colors.foreground else colors.foregroundMuted,
                )
            }
            state.actionError?.let { err ->
                GoatSelectionContainer {
                    Text(
                        text = tr.message(err),
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.danger,
                    )
                }
            }
        }
    }
}

@Composable
private fun ReviewerSearchInput(
    value: String,
    onValueChange: (String) -> Unit,
    placeholder: String,
    accessibilityLabel: String,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    var focused by remember { mutableStateOf(false) }
    OutlinedTextField(
        value = value,
        onValueChange = onValueChange,
        singleLine = true,
        trailingIcon = { GoatSearchClearButton(value, focused, onClear = { onValueChange("") }) },
        placeholder = {
            Text(
                text = tr(placeholder),
                style = MaterialTheme.typography.bodyMedium,
                color = colors.foregroundMuted,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        },
        textStyle = MaterialTheme.typography.bodyMedium.copy(color = colors.foreground),
        shape = RoundedCornerShape(12.dp),
        colors = OutlinedTextFieldDefaults.colors(
            focusedBorderColor = colors.focus,
            unfocusedBorderColor = colors.groupedCard,
            focusedContainerColor = colors.groupedCard,
            unfocusedContainerColor = colors.groupedCard,
            focusedTextColor = colors.foreground,
            unfocusedTextColor = colors.foreground,
        ),
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.MinTouchTarget)
            .onFocusChanged { focused = it.isFocused }
            .semantics { contentDescription = tr(accessibilityLabel) },
    )
}
