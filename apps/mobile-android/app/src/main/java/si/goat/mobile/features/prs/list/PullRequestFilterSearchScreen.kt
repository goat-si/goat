package si.goat.mobile.features.prs.list

import si.goat.mobile.features.prs.ui.rememberRetained
import si.goat.mobile.features.prs.ui.retainedKey
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.prs.data.PullRequestFilterOptionKind
import si.goat.mobile.features.prs.data.PullRequestRoutes
import si.goat.mobile.features.prs.ui.PullRequestCardGroup
import si.goat.mobile.features.prs.ui.PullRequestCardHeader
import si.goat.mobile.features.prs.ui.PullRequestEmptyState
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.components.GoatSearchField
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.l10n.appCopy

/**
 * Port of Android branch of `apps/mobile/src/features/pull-requests/PullRequestSearchSheet.tsx:16-60`:
 * pushed card with a back header and search field above the scrolling list.
 */
@Composable
fun PullRequestSearchSheet(
    title: String,
    placeholder: String,
    query: String,
    onQueryChange: (String) -> Unit,
    onBack: () -> Unit,
    modifier: Modifier = Modifier,
    content: @Composable (PaddingValues) -> Unit,
) {
    val bottomInset = WindowInsets.navigationBars.asPaddingValues().calculateBottomPadding()
    Column(
        modifier = modifier
            .fillMaxSize()
            .background(GoatTheme.colors.screen)
            .imePadding(),
    ) {
        PullRequestCardHeader(title = title, onBack = onBack)
        Box(
            modifier = Modifier
                .fillMaxWidth()
                .background(GoatTheme.colors.screen)
                .padding(start = 16.dp, end = 16.dp, top = 8.dp, bottom = 12.dp),
        ) {
            GoatSearchField(
                query = query,
                placeholder = placeholder,
                onQueryChange = onQueryChange,
            )
        }
        Box(modifier = Modifier.weight(1f).fillMaxWidth()) {
            content(PaddingValues(start = 16.dp, end = 16.dp, top = 4.dp, bottom = bottomInset + 16.dp))
        }
    }
}

/**
 * Route screen for `GoatRoute.PullRequestFilterSearch` (`Stack.tsx:767-783`,
 * `features/pull-requests/PullRequestFilterSearchScreen.tsx:86-216`).
 */
@Composable
fun PullRequestFilterSearchScreen(
    route: GoatRoute.PullRequestFilterSearch,
    coreClient: GoatCoreClient,
    modifier: Modifier = Modifier,
    preferencesStore: PullRequestListPreferencesStore? = null,
    externalHolder: PullRequestFilterSearchStateHolder? = null,
) {
    val tr = appCopy()
    val navigator = LocalGoatNavigator.current
    val context = LocalContext.current
    val scope = rememberCoroutineScope()

    val kind = PullRequestRoutes.filterKind(route.params) ?: PullRequestFilterOptionKind.LABELS
    val environmentId = PullRequestRoutes.filterEnvironmentId(route.params)
    val environmentIds = PullRequestRoutes.filterEnvironmentIds(route.params)
    val suggestions = PullRequestRoutes.filterSuggestions(route.params)
    val labelColors = PullRequestRoutes.filterLabelColors(route.params)

    val resolvedStore = remember(context, preferencesStore) {
        preferencesStore ?: PullRequestListStoreRegistry.forContext(context)
    }

    val holder = rememberRetained(
        retainedKey("PullRequestFilterSearchStateHolder", coreClient, kind, environmentId, environmentIds, suggestions, labelColors, resolvedStore, externalHolder),
    ) { retainedScope ->
        externalHolder ?: PullRequestFilterSearchStateHolder(
            kind = kind,
            environmentId = environmentId,
            environmentIds = environmentIds,
            suggestions = suggestions,
            initialLabelColors = labelColors,
            coreClient = coreClient,
            preferencesStore = resolvedStore,
            scope = retainedScope,
        )
    }
    LaunchedEffect(holder) { holder.start() }

    val uiState by holder.uiState.collectAsStateWithLifecycle()
    val isLabels = kind == PullRequestFilterOptionKind.LABELS

    PullRequestSearchSheet(
        title = if (isLabels) tr("Filter by label") else tr("Filter by author"),
        placeholder = if (isLabels) tr("Search labels") else tr("Search authors"),
        query = uiState.query,
        onQueryChange = holder::updateQuery,
        onBack = { navigator.goBack() },
        modifier = modifier,
    ) { contentPadding ->
        LazyColumn(
            modifier = Modifier.fillMaxSize(),
            contentPadding = contentPadding,
        ) {
            if (uiState.rows.isEmpty()) {
                item(key = "filter-search-empty") {
                    if (uiState.waiting) {
                        Box(
                            modifier = Modifier.fillMaxWidth().padding(vertical = 32.dp),
                            contentAlignment = Alignment.Center,
                        ) {
                            CircularProgressIndicator(
                                color = GoatTheme.colors.foreground,
                                strokeWidth = 2.dp,
                                modifier = Modifier.size(24.dp),
                            )
                        }
                    } else {
                        PullRequestEmptyState(
                            title = when {
                                uiState.failed -> tr("Couldn't search the host")
                                isLabels -> tr("No matching labels")
                                else -> tr("No matching authors")
                            },
                            detail = when {
                                uiState.failed -> tr("The host didn't answer. Try again in a moment.")
                                isLabels -> tr("Search the labels of the repositories this list covers.")
                                else -> tr("Search people by name or handle on the repositories' hosts.")
                            },
                        )
                    }
                }
            } else {
                item(key = "filter-search-group") {
                    PullRequestCardGroup {
                        uiState.rows.forEachIndexed { index, value ->
                            val isSelected = uiState.isSelected(value)
                            FilterChoiceSelectionRow(
                                title = value,
                                isLabels = isLabels,
                                selected = isSelected,
                                colorHex = uiState.labelColors[value.lowercase()],
                                showDivider = index < uiState.rows.lastIndex,
                                onClick = {
                                    val shouldClose = holder.toggleChoice(value)
                                    if (shouldClose) navigator.goBack()
                                },
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun FilterChoiceSelectionRow(
    title: String,
    isLabels: Boolean,
    selected: Boolean,
    colorHex: String?,
    showDivider: Boolean,
    onClick: () -> Unit,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    Column(modifier = Modifier.fillMaxWidth()) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = 56.dp)
                .semantics(mergeDescendants = true) {
                    this.selected = selected
                }
                .clickable(
                    role = if (isLabels) Role.Checkbox else Role.RadioButton,
                    onClick = onClick,
                )
                .padding(horizontal = 16.dp, vertical = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            if (isLabels) {
                PullRequestLabelDot(colorHex = colorHex)
            }
            Text(
                text = title,
                style = MaterialTheme.typography.bodyLarge,
                color = colors.foreground,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
            if (selected) {
                Icon(
                    imageVector = Icons.Rounded.Check,
                    contentDescription = tr("Selected"),
                    tint = colors.foreground,
                    modifier = Modifier.size(20.dp),
                )
            }
        }
        if (showDivider) {
            HorizontalDivider(
                thickness = GoatTokens.BorderWidth,
                color = colors.divider,
                modifier = Modifier.padding(start = if (isLabels) 38.dp else 16.dp),
            )
        }
    }
}
