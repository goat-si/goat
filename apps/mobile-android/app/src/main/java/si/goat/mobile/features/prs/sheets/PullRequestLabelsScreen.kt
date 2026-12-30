package si.goat.mobile.features.prs.sheets

import androidx.compose.foundation.background
import si.goat.mobile.designsystem.components.GoatSelectionContainer
import si.goat.mobile.features.prs.ui.rememberRetained
import si.goat.mobile.features.prs.ui.retainedKey
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.union
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.prs.data.PullRequestLabelCandidate
import si.goat.mobile.features.prs.data.PullRequestTarget
import si.goat.mobile.features.prs.ui.PullRequestCircleButton
import si.goat.mobile.features.prs.ui.PullRequestEmptyState
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.components.GoatSearchField
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.l10n.appCopy

/**
 * Searchable label picker, pushed as a card on Android (`Stack.tsx:754-766`,
 * `PullRequestLabelsScreen.tsx:55-192`, `PullRequestSearchSheet.tsx:36-54`).
 */
@Composable
internal fun PullRequestLabelsScreen(
    coreClient: GoatCoreClient,
    target: PullRequestTarget,
) {
    val navigator = LocalGoatNavigator.current
    val scope = rememberCoroutineScope()
    val holder = rememberRetained(retainedKey("PullRequestLabelsStateHolder", coreClient, target)) { retainedScope ->
        PullRequestLabelsStateHolder(
            coreClient = coreClient,
            target = target,
            scope = retainedScope,
        )
    }
    val state by holder.uiState.collectAsStateWithLifecycle()

    PullRequestLabelsBody(
        state = state,
        onBack = { navigator.goBack() },
        onQueryChange = holder::updateQuery,
        onToggleLabel = holder::toggleLabel,
        onRetry = holder::refresh,
    )
}

@Composable
internal fun PullRequestLabelsBody(
    state: PullRequestLabelsUiState,
    onBack: () -> Unit,
    onQueryChange: (String) -> Unit,
    onToggleLabel: (PullRequestLabelCandidate) -> Unit,
    onRetry: () -> Unit,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    Column(
        modifier = Modifier
            .fillMaxSize()
            .background(colors.screen)
            .windowInsetsPadding(WindowInsets.statusBars)
            .windowInsetsPadding(
                WindowInsets.ime.union(WindowInsets.navigationBars).only(WindowInsetsSides.Bottom),
            ),
    ) {
        // Android pushed search card header without a bottom hairline (`PullRequestSearchSheet.tsx:38-53`).
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = GoatTokens.HeaderRowHeight)
                .padding(horizontal = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(GoatTokens.HeaderActionGap),
        ) {
            PullRequestCircleButton(
                icon = Icons.AutoMirrored.Rounded.ArrowBack,
                contentDescription = tr("Back"),
                onClick = onBack,
            )
            Text(
                text = tr("Labels"),
                style = MaterialTheme.typography.titleMedium,
                color = colors.foreground,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier
                    .weight(1f)
                    .padding(horizontal = 4.dp)
                    .semantics { heading() },
            )
        }
        Box(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp)
                .padding(top = 4.dp, bottom = 12.dp),
        ) {
            GoatSearchField(
                query = state.query,
                placeholder = tr("Search labels"),
                onQueryChange = onQueryChange,
            )
        }

        LazyColumn(
            modifier = Modifier
                .fillMaxWidth()
                .weight(1f),
            contentPadding = PaddingValues(horizontal = 16.dp, vertical = 8.dp),
        ) {
            if (state.readOnlyReason != null || state.actionError != null) {
                item(key = "notices") {
                    Column(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(bottom = 12.dp),
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        state.readOnlyReason?.let { reason ->
                            Text(
                                text = tr.message(reason),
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
            }

            if (state.candidates.isEmpty()) {
                item(key = "empty") {
                    if (state.isLoading) {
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
                        val needle = state.query.trim()
                        PullRequestEmptyState(
                            title = when {
                                state.loadError != null -> tr("Couldn't load labels")
                                needle.isNotEmpty() -> tr("No matching labels")
                                else -> tr("This repository has no labels")
                            },
                            detail = state.loadError ?: if (needle.isNotEmpty()) {
                                tr("Try another name.")
                            } else {
                                tr("Create labels on the provider to use them here.")
                            },
                            actionLabel = if (state.loadError != null) tr("Retry") else null,
                            onAction = if (state.loadError != null) onRetry else null,
                        )
                    }
                }
            } else {
                itemsIndexed(
                    items = state.candidates,
                    key = { _, item -> "label:${item.name}" },
                ) { index, item ->
                    LabelChoiceRow(
                        item = item,
                        selected = state.isSelected(item),
                        allowed = state.allowed,
                        isFirst = index == 0,
                        isLast = index == state.candidates.lastIndex,
                        onChoose = { onToggleLabel(item) },
                    )
                }
            }

            if (state.truncated) {
                item(key = "truncated") {
                    Text(
                        text = tr("This repository has more labels than are listed here. Apply the rest on the provider."),
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                        modifier = Modifier.padding(vertical = 16.dp),
                    )
                }
            }
        }
    }
}

/**
 * Grouped checkbox selection row with a label dot (`PullRequestLabelsScreen.tsx:24-53`,
 * `SelectionRow.tsx:25-103`, `PullRequestLabelDot.tsx:4-11`).
 */
@Composable
private fun LabelChoiceRow(
    item: PullRequestLabelCandidate,
    selected: Boolean,
    allowed: Boolean,
    isFirst: Boolean,
    isLast: Boolean,
    onChoose: () -> Unit,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    val shape = RoundedCornerShape(
        topStart = if (isFirst) GoatTokens.ExpandedCardRadius else 0.dp,
        topEnd = if (isFirst) GoatTokens.ExpandedCardRadius else 0.dp,
        bottomStart = if (isLast) GoatTokens.ExpandedCardRadius else 0.dp,
        bottomEnd = if (isLast) GoatTokens.ExpandedCardRadius else 0.dp,
    )
    val dotColor = parsePullRequestLabelColor(item.color) ?: Color.Transparent
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .clip(shape)
            .background(colors.card),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = 56.dp)
                .alpha(if (allowed) 1f else 0.45f)
                .semantics(mergeDescendants = true) {
                    this.selected = selected
                    stateDescription = if (selected) tr("Selected") else tr("Not selected")
                }
                .clickable(enabled = allowed, role = Role.Checkbox, onClick = onChoose)
                .padding(horizontal = 16.dp, vertical = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            // Uncolored labels keep the 10dp room so names stay aligned (`PullRequestLabelDot.tsx:3`).
            Box(
                modifier = Modifier
                    .size(10.dp)
                    .clip(CircleShape)
                    .background(dotColor),
            )
            Column(
                modifier = Modifier.weight(1f),
                verticalArrangement = Arrangement.spacedBy(2.dp),
            ) {
                Text(
                    text = item.name,
                    style = MaterialTheme.typography.bodyLarge.copy(fontWeight = FontWeight.Medium),
                    color = colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                if (!item.description.isNullOrBlank()) {
                    Text(
                        text = item.description,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
            if (selected) {
                Icon(
                    imageVector = Icons.Rounded.Check,
                    contentDescription = null,
                    tint = colors.focus,
                    modifier = Modifier.size(20.dp),
                )
            }
        }
        if (!isLast) {
            HorizontalDivider(
                thickness = GoatTokens.BorderWidth,
                color = colors.divider,
                modifier = Modifier.padding(start = 38.dp),
            )
        }
    }
}
