package si.goat.mobile.features.mediastudio

import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.GridItemSpan
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.ChevronLeft
import androidx.compose.material.icons.rounded.ErrorOutline
import androidx.compose.material.icons.rounded.PhotoLibrary
import androidx.compose.material.icons.rounded.WifiOff
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.LocalViewModelStoreOwner
import si.goat.mobile.ui.components.GoatFeedbackBanner
import si.goat.mobile.ui.components.GoatFilterPill
import si.goat.mobile.ui.components.GoatSearchField
import si.goat.mobile.ui.components.GoatStateCard
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

/**
 * Primary Media Studio surface with active jobs progress, 2-column gallery grid,
 * preview detail sheet, export feedback, asset-ID-bound delete confirmation, and generate sheet.
 */
@Composable
fun MediaStudioScreen(
    client: MediaStudioClient,
    onBack: (() -> Unit)? = null,
    modifier: Modifier = Modifier,
) {
    val owner = LocalViewModelStoreOwner.current
    val viewModel = if (owner != null) {
        val providerKey = "m4b_media_studio_${client::class.java.name}_${System.identityHashCode(client)}"
        remember(owner, client) {
            ViewModelProvider(owner, MediaStudioViewModel.factory(client))[
                providerKey,
                MediaStudioViewModel::class.java,
            ]
        }
    } else {
        remember(client) { MediaStudioViewModel(client = client) }
    }
    MediaStudioScreen(
        viewModel = viewModel,
        onBack = onBack,
        modifier = modifier,
    )
}

@Composable
fun MediaStudioScreen(
    viewModel: MediaStudioViewModel,
    onBack: (() -> Unit)? = null,
    modifier: Modifier = Modifier,
) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val colors = GoatTheme.colors

    LaunchedEffect(viewModel) {
        if (viewModel.uiState.value.loadState is MediaStudioLoadState.Idle) {
            viewModel.launchLoad()
        }
    }

    Column(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen)
            .statusBarsPadding()
            .navigationBarsPadding()
            .imePadding(),
    ) {
        MediaStudioHeaderBar(
            cacheStats = state.cacheStats,
            onBack = onBack,
            onOpenGenerate = viewModel::openGenerateSheet,
        )

        MediaStudioFilterBar(
            filter = state.filter,
            onQueryChange = { query -> viewModel.launchSetSearchQuery(query) },
            onKindSelect = { kind -> viewModel.launchSetKindFilter(kind) },
            onSourceToggle = { source ->
                val next = if (state.filter.source == source) null else source
                viewModel.launchSetSourceFilter(next)
            },
        )

        HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.border)

        val banner = state.actionBanner
        if (banner != null) {
            Box(modifier = Modifier.padding(horizontal = GoatTokens.HeaderEdgePadding, vertical = 8.dp)) {
                GoatFeedbackBanner(
                    message = banner.message,
                    isWarning = banner.tone == MediaStudioActionBanner.Tone.WARNING,
                    isDanger = banner.tone == MediaStudioActionBanner.Tone.DANGER,
                    onDismiss = viewModel::dismissBanner,
                )
            }
        }

        Box(modifier = Modifier.weight(1f).fillMaxWidth()) {
            when (val loadState = state.loadState) {
                MediaStudioLoadState.Idle, MediaStudioLoadState.Loading -> {
                    Box(
                        modifier = Modifier
                            .fillMaxSize()
                            .padding(24.dp),
                        contentAlignment = Alignment.Center,
                    ) {
                        GoatStateCard(
                            icon = Icons.Rounded.PhotoLibrary,
                            headline = "Loading Media Studio",
                            detail = "Syncing gallery assets, active jobs, and local preview cache.",
                            isLoading = true,
                        )
                    }
                }

                is MediaStudioLoadState.Offline -> {
                    Box(
                        modifier = Modifier
                            .fillMaxSize()
                            .padding(24.dp),
                        contentAlignment = Alignment.Center,
                    ) {
                        GoatStateCard(
                            icon = Icons.Rounded.WifiOff,
                            headline = "Media Studio offline",
                            detail = loadState.reason,
                            primaryLabel = "Retry",
                            onPrimaryClick = { viewModel.launchLoad() },
                        )
                    }
                }

                is MediaStudioLoadState.Failed -> {
                    Box(
                        modifier = Modifier
                            .fillMaxSize()
                            .padding(24.dp),
                        contentAlignment = Alignment.Center,
                    ) {
                        GoatStateCard(
                            icon = Icons.Rounded.ErrorOutline,
                            headline = "Could not load Media Studio",
                            detail = loadState.message,
                            primaryLabel = "Retry",
                            onPrimaryClick = { viewModel.launchLoad() },
                        )
                    }
                }

                MediaStudioLoadState.Loaded -> {
                    val galleryAssets = state.filteredAssets
                    val activeJobs = state.activeJobs
                    if (galleryAssets.isEmpty() && activeJobs.isEmpty()) {
                        Box(
                            modifier = Modifier
                                .fillMaxSize()
                                .padding(24.dp),
                            contentAlignment = Alignment.Center,
                        ) {
                            val isDefault = state.filter.isDefault
                            GoatStateCard(
                                icon = Icons.Rounded.PhotoLibrary,
                                headline = if (isDefault) "No media yet" else "No matching media",
                                detail = if (isDefault) {
                                    "Generate an image, video, or audio asset to populate your Media Studio gallery."
                                } else {
                                    "Clear the search or kind/source filters to browse all assets."
                                },
                                primaryLabel = if (isDefault) "Generate media" else "Clear filters",
                                onPrimaryClick = {
                                    if (isDefault) {
                                        viewModel.openGenerateSheet()
                                    } else {
                                        viewModel.launchClearFilters()
                                    }
                                },
                            )
                        }
                    } else {
                        LazyVerticalGrid(
                            columns = GridCells.Fixed(2),
                            contentPadding = PaddingValues(GoatTokens.HeaderEdgePadding),
                            horizontalArrangement = Arrangement.spacedBy(12.dp),
                            verticalArrangement = Arrangement.spacedBy(12.dp),
                            modifier = Modifier.fillMaxSize(),
                        ) {
                            if (activeJobs.isNotEmpty()) {
                                item(
                                    key = "media-active-jobs",
                                    span = { GridItemSpan(maxLineSpan) },
                                ) {
                                    MediaActiveJobsSection(
                                        jobs = activeJobs,
                                        onCancelJob = { jobId -> viewModel.launchCancelJob(jobId) },
                                    )
                                }
                            }

                            if (galleryAssets.isNotEmpty()) {
                                item(
                                    key = "media-gallery-header",
                                    span = { GridItemSpan(maxLineSpan) },
                                ) {
                                    Row(
                                        verticalAlignment = Alignment.CenterVertically,
                                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                                        modifier = Modifier.padding(top = if (activeJobs.isNotEmpty()) 4.dp else 0.dp),
                                    ) {
                                        Text(
                                            text = "Gallery",
                                            style = MaterialTheme.typography.titleMedium,
                                            color = colors.foreground,
                                        )
                                        Text(
                                            text = galleryAssets.size.toString(),
                                            style = GoatTokens.TabularNumericStyle,
                                            color = colors.foregroundMuted,
                                        )
                                    }
                                }

                                items(
                                    items = galleryAssets,
                                    key = { it.assetId },
                                ) { asset ->
                                    MediaAssetGridCard(
                                        asset = asset,
                                        onSelect = { viewModel.openPreview(asset) },
                                    )
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    val previewAsset = state.selectedAssetForPreview
    if (previewAsset != null) {
        val isDeleting = (state.deleteConfirmation as? MediaDeleteConfirmationState.Deleting)
            ?.assetId == previewAsset.assetId
        MediaAssetPreviewSheet(
            asset = previewAsset,
            isDeleting = isDeleting,
            onExport = { viewModel.launchExportAsset(previewAsset.assetId) },
            onRequestDelete = { viewModel.requestDeleteConfirmation(previewAsset) },
            onClose = viewModel::closePreview,
        )
    }

    val pendingDeleteAsset = state.deleteConfirmation.pendingAsset
    if (pendingDeleteAsset != null) {
        val targetAssetId = pendingDeleteAsset.assetId
        val targetLabel = pendingDeleteAsset.prompt?.take(80)?.takeIf { it.isNotBlank() } ?: targetAssetId
        AlertDialog(
            onDismissRequest = viewModel::cancelDeleteConfirmation,
            containerColor = colors.card,
            shape = RoundedCornerShape(GoatTokens.ExpandedCardRadius),
            title = {
                Text(
                    text = "Delete media asset?",
                    style = MaterialTheme.typography.titleLarge,
                    color = colors.foreground,
                )
            },
            text = {
                Text(
                    text = "Remove \"$targetLabel\" ($targetAssetId · ${pendingDeleteAsset.kind.label} · ${pendingDeleteAsset.formattedResolution}) from Media Studio and evict its local preview cache?",
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                )
            },
            confirmButton = {
                TextButton(
                    onClick = { viewModel.launchConfirmDeleteAsset(expectedAssetId = targetAssetId) },
                    colors = ButtonDefaults.textButtonColors(contentColor = colors.danger),
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Text(text = "Delete Asset")
                }
            },
            dismissButton = {
                TextButton(
                    onClick = viewModel::cancelDeleteConfirmation,
                    colors = ButtonDefaults.textButtonColors(contentColor = colors.foreground),
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Text(text = "Cancel")
                }
            },
        )
    }

    if (state.isGenerateSheetPresented) {
        MediaGenerateSheet(
            draft = state.generationDraft,
            isSubmitting = state.isSubmittingJob,
            errorMessage = state.generationErrorMessage,
            onDraftChange = { viewModel.updateGenerationDraft(it) },
            onSubmit = { viewModel.launchEnqueueGeneration() },
            onCancel = viewModel::closeGenerateSheet,
        )
    }
}

@Composable
private fun MediaStudioHeaderBar(
    cacheStats: MediaPreviewCacheStats,
    onBack: (() -> Unit)?,
    onOpenGenerate: () -> Unit,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.HeaderRowHeight)
            .padding(horizontal = GoatTokens.HeaderEdgePadding, vertical = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        if (onBack != null) {
            IconButton(
                onClick = onBack,
                modifier = Modifier.size(GoatTokens.MinTouchTarget),
            ) {
                Icon(
                    imageVector = Icons.Rounded.ChevronLeft,
                    contentDescription = "Back",
                    tint = colors.foreground,
                )
            }
        }

        Column(modifier = Modifier.weight(1f)) {
            Text(
                text = "Media Studio",
                style = MaterialTheme.typography.headlineSmall,
                color = colors.foreground,
            )
            Text(
                text = "Cache ${cacheStats.entryCount}/${cacheStats.maxEntries} · ${MediaByteFormatter.format(cacheStats.totalBytes)}",
                style = GoatTokens.TabularNumericStyle,
                color = colors.foregroundMuted,
            )
        }

        IconButton(
            onClick = onOpenGenerate,
            modifier = Modifier.size(GoatTokens.MinTouchTarget),
        ) {
            Icon(
                imageVector = Icons.Rounded.Add,
                contentDescription = "Generate media",
                tint = colors.foreground,
                modifier = Modifier.size(22.dp),
            )
        }
    }
}

@Composable
private fun MediaStudioFilterBar(
    filter: MediaGalleryFilter,
    onQueryChange: (String) -> Unit,
    onKindSelect: (MediaAssetKind?) -> Unit,
    onSourceToggle: (MediaAssetSource) -> Unit,
) {
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = GoatTokens.HeaderEdgePadding)
            .padding(bottom = 10.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        GoatSearchField(
            query = filter.query,
            placeholder = "Search prompts, models, or IDs",
            onQueryChange = onQueryChange,
        )

        Row(
            modifier = Modifier
                .fillMaxWidth()
                .horizontalScroll(rememberScrollState()),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            GoatFilterPill(
                label = "All",
                selected = filter.kind == null,
                onClick = { onKindSelect(null) },
            )
            MediaAssetKind.entries.forEach { kind ->
                GoatFilterPill(
                    label = kind.label,
                    selected = filter.kind == kind,
                    onClick = { onKindSelect(kind) },
                )
            }
            MediaAssetSource.entries.forEach { source ->
                GoatFilterPill(
                    label = source.label,
                    selected = filter.source == source,
                    onClick = { onSourceToggle(source) },
                )
            }
        }
    }
}
