package si.goat.mobile.features.pullrequests

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.CallMerge
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material.icons.rounded.Warning
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.ViewModelStore
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.PrDetailItem
import si.goat.mobile.ui.components.GoatFeedbackBanner
import si.goat.mobile.ui.components.GoatFilterPill
import si.goat.mobile.ui.components.GoatSearchField
import si.goat.mobile.ui.components.GoatStateCard
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

internal class PullRequestsDestinationStoreHolder : ViewModel() {
    private val stores = mutableMapOf<String, ViewModelStore>()

    fun storeFor(key: String): ViewModelStore = stores.getOrPut(key) { ViewModelStore() }

    fun clear(key: String) {
        stores.remove(key)?.clear()
    }

    override fun onCleared() {
        stores.values.forEach { it.clear() }
        stores.clear()
        super.onCleared()
    }
}

@Composable
fun PullRequestsScreen(
    coreClient: GoatCoreClient,
    onNavigateBack: () -> Unit,
    onJumpToDiff: ((PrDetailItem) -> Unit)? = null,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val storeHolder: PullRequestsDestinationStoreHolder = viewModel()
    val destinationKey = "prs:${coreClient::class.java.name}"
    val viewModel = remember(storeHolder, destinationKey) {
        val store = storeHolder.storeFor(destinationKey)
        ViewModelProvider(
            store,
            PullRequestsViewModel.factory(coreClient = coreClient),
        )[PullRequestsViewModel::class.java]
    }
    viewModel.attachClient(coreClient)

    val dismissDestination: () -> Unit = {
        storeHolder.clear(destinationKey)
        onNavigateBack()
    }

    val state by viewModel.uiState.collectAsStateWithLifecycle()

    LaunchedEffect(viewModel) {
        if (state.listState is PullRequestsLoadState.Idle) {
            viewModel.load()
        }
    }

    BackHandler {
        if (state.selectedPrId != null) {
            viewModel.closeDetail()
        } else {
            dismissDestination()
        }
    }

    if (state.selectedPrId != null) {
        PrDetailOverlayScreen(
            state = state,
            viewModel = viewModel,
            onInspectDiff = { detail ->
                viewModel.closeDetail()
                onJumpToDiff?.invoke(detail)
            },
            modifier = modifier,
        )
        return
    }

    Column(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen)
            .windowInsetsPadding(WindowInsets.statusBars)
            .navigationBarsPadding()
            .imePadding(),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .height(GoatTokens.HeaderRowHeight)
                .padding(horizontal = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            IconButton(onClick = dismissDestination, modifier = Modifier.size(GoatTokens.MinTouchTarget)) {
                Icon(Icons.AutoMirrored.Rounded.ArrowBack, contentDescription = "Back", tint = colors.foreground)
            }
            Text(
                text = "Pull Requests",
                style = MaterialTheme.typography.titleLarge,
                color = colors.foreground,
                modifier = Modifier.weight(1f).padding(horizontal = 8.dp),
            )
            IconButton(onClick = viewModel::load, modifier = Modifier.size(GoatTokens.MinTouchTarget)) {
                Icon(Icons.Rounded.Refresh, contentDescription = "Refresh pull requests", tint = colors.foreground)
            }
        }
        HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)

        Column(
            modifier = Modifier.padding(horizontal = 16.dp, vertical = 10.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            GoatSearchField(
                query = state.searchQuery,
                placeholder = "Search PR title, #number, branch, author",
                onQueryChange = viewModel::updateSearchQuery,
            )
            // PHIL-06 optical rhythm: state pills fused tightly, wider gap before Watched toggle.
            Row(
                modifier = Modifier.horizontalScroll(rememberScrollState()),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                for (option in PrStateFilterOption.entries) {
                    GoatFilterPill(
                        label = option.label,
                        selected = state.stateFilter == option,
                        onClick = { viewModel.selectStateFilter(option) },
                    )
                }
                Spacer(modifier = Modifier.width(6.dp))
                GoatFilterPill(
                    label = "Watched",
                    count = state.snapshot?.watchedCount,
                    selected = state.watchedOnly,
                    onClick = viewModel::toggleWatchedOnly,
                )
            }
            if (state.actionMessage != null) {
                GoatFeedbackBanner(
                    message = state.actionMessage.orEmpty(),
                    isWarning = state.actionMessageTone == PrFeedbackTone.WARNING,
                    isDanger = state.actionMessageTone == PrFeedbackTone.DANGER,
                    onDismiss = viewModel::dismissActionMessage,
                )
            }
        }
        HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)

        when (val listLoad = state.listState) {
            is PullRequestsLoadState.Idle, is PullRequestsLoadState.Loading -> Column(modifier = Modifier.padding(16.dp)) {
                GoatStateCard(
                    icon = Icons.Rounded.CallMerge,
                    headline = "Loading pull requests",
                    detail = "Fetching PR state, checks, and review status.",
                    isLoading = true,
                )
            }
            is PullRequestsLoadState.Failed -> Column(modifier = Modifier.padding(16.dp)) {
                GoatStateCard(
                    icon = Icons.Rounded.Warning,
                    headline = "Could not load pull requests",
                    detail = listLoad.message,
                    primaryLabel = "Retry",
                    onPrimaryClick = viewModel::load,
                )
            }
            is PullRequestsLoadState.Loaded -> {
                val items = listLoad.snapshot.items
                if (items.isEmpty()) {
                    Column(modifier = Modifier.padding(16.dp)) {
                        GoatStateCard(
                            icon = Icons.Rounded.CallMerge,
                            headline = "No pull requests found",
                            detail = "Adjust state, search, or watched filters to view pull requests.",
                            primaryLabel = "Reset filters",
                            onPrimaryClick = viewModel::resetFilters,
                        )
                    }
                } else {
                    LazyColumn(
                        contentPadding = PaddingValues(16.dp),
                        modifier = Modifier.fillMaxSize(),
                    ) {
                        itemsIndexed(items, key = { _, pr -> pr.prId }) { index, pr ->
                            PrListRowCard(
                                summary = pr,
                                isFirst = index == 0,
                                isLast = index == items.lastIndex,
                                onTap = { viewModel.openDetail(pr.prId) },
                                onToggleWatch = { viewModel.toggleWatch(pr.prId, pr.watched) },
                            )
                        }
                    }
                }
            }
        }
    }
}
