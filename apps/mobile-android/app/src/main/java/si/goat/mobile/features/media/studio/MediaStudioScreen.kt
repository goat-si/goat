package si.goat.mobile.features.media.studio

import android.net.Uri
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.lazy.staggeredgrid.LazyVerticalStaggeredGrid
import androidx.compose.foundation.lazy.staggeredgrid.StaggeredGridCells
import androidx.compose.foundation.lazy.staggeredgrid.StaggeredGridItemSpan
import androidx.compose.foundation.lazy.staggeredgrid.items
import androidx.compose.foundation.lazy.staggeredgrid.rememberLazyStaggeredGridState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.outlined.Photo
import androidx.compose.material.icons.outlined.WarningAmber
import androidx.compose.material.icons.rounded.Tune
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.pulltorefresh.PullToRefreshDefaults
import androidx.compose.material3.pulltorefresh.pullToRefresh
import androidx.compose.material3.pulltorefresh.rememberPullToRefreshState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.repeatOnLifecycle
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import si.goat.mobile.R
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.media.MediaLibraryFilter
import si.goat.mobile.designsystem.components.DomainHeader
import si.goat.mobile.designsystem.components.DomainHeaderIconButton
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.theme.GoatTheme

/**
 * Entry composable for `GoatRoute.MediaStudio` (`Stack.tsx:675-682`,
 * `apps/mobile/src/features/media-gen/MobileMediaStudioScreen.tsx`).
 */
@Composable
fun MediaStudioDestination(
    route: GoatRoute.MediaStudio,
    coreClient: GoatCoreClient,
) {
    val navigator = LocalGoatNavigator.current
    val workspace by coreClient.workspace.collectAsStateWithLifecycle()
    val newTaskCatalog by coreClient.newTaskCatalog.collectAsStateWithLifecycle()
    val connectedEnvId = (workspace.connectionState as? CoreConnectionState.Connected)?.environmentId
    val hostKnown = mediaStudioHostKnown(route.environmentId, workspace.hosts.map { it.id }, connectedEnvId)

    if (!hostKnown) {
        MediaConnectHostEmpty(onBack = { navigator.goBack() })
        return
    }

    val environment = newTaskCatalog.environments.firstOrNull { it.environmentId == route.environmentId }
    val fleetTransportEnvId = environment
        ?.fleet
        ?.transportEnvironmentId
        ?.takeIf { it.isNotBlank() && it != route.environmentId }
    val relayedNotice = fleetTransportEnvId?.let {
        stringResource(R.string.b25_media_relayed, environment.label.ifBlank { route.environmentId })
    }
    val isLiveClient = coreClient is si.goat.mobile.core.rpc.LiveGoatCoreClient ||
        coreClient is si.goat.mobile.core.rpc.CutoverGatedGoatCoreClient
    val routedHostCalls = remember(coreClient, isLiveClient, route.environmentId, fleetTransportEnvId, relayedNotice) {
        if (fleetTransportEnvId != null && isLiveClient) {
            val wireTarget = si.goat.mobile.core.media.LiveMediaHostCalls.encodeFleetTarget(
                fleetTransportEnvId,
                route.environmentId,
            )
            FleetRoutedMediaHostCalls(coreClient, route.environmentId, wireTarget, relayedNotice.orEmpty())
        } else {
            coreClient
        }
    }

    val scope = rememberCoroutineScope()
    val controller = remember(route.environmentId, routedHostCalls) {
        MediaStudioController(
            environmentId = route.environmentId,
            hostCalls = routedHostCalls,
            scope = scope,
        )
    }
    DisposableEffect(controller) {
        onDispose { controller.dispose() }
    }

    val appContext = LocalContext.current.applicationContext
    remember(appContext) {
        UnifiedMediaCache.initCacheDir(appContext.cacheDir)
        true
    }
    val hostScopeTag = remember(coreClient, isLiveClient) {
        if (isLiveClient) "live"
        else "client@${System.identityHashCode(coreClient)}"
    }
    val loadBitmap: suspend (String, Int) -> ImageBitmap? = remember(route.environmentId, routedHostCalls, hostScopeTag) {
        { path, targetWidthPx ->
            val bucketWidth = bucketDecodeWidthPx(targetWidthPx)
            val memKey = "$hostScopeTag:${mediaStudioTileCacheKey(route.environmentId, path, bucketWidth)}"
            val cached = UnifiedMediaCache.getMemory(memKey) as? CachedDecodedMedia.Raster
            if (cached != null) {
                cached.imageBitmap
            } else {
                UnifiedMediaCache.withSingleFlight(memKey) {
                    (UnifiedMediaCache.getMemory(memKey) as? CachedDecodedMedia.Raster)?.imageBitmap
                        ?: run {
                            val diskKey = "$hostScopeTag:${mediaStudioDiskKey(route.environmentId, path)}"
                            if (!isDeviceMediaUri(path)) {
                                val diskEntry = withContext(Dispatchers.IO) { UnifiedMediaCache.getDisk(diskKey) }
                                if (diskEntry != null) {
                                    val fromDisk = withContext(Dispatchers.Default) {
                                        decodeBoundedMediaBitmapFromFile(
                                            file = diskEntry.file,
                                            targetWidthPx = bucketWidth,
                                        )
                                    }
                                    if (fromDisk != null) {
                                        UnifiedMediaCache.putMemory(
                                            memKey,
                                            CachedDecodedMedia.Raster(
                                                bitmap = null,
                                                imageBitmap = fromDisk.image,
                                                byteCount = fromDisk.byteCount,
                                                diskFile = diskEntry.file,
                                            ),
                                        )
                                        return@withSingleFlight fromDisk.image
                                    }
                                }
                            }
                            // A photo picked on the phone is read on the phone (bounded); host paths come from the host.
                            val bytes = if (isDeviceMediaUri(path)) {
                                (readPickedImageFromUri(appContext, Uri.parse(path)) as? PickedImageReadResult.Success)?.bytes
                            } else {
                                (routedHostCalls.fetchMediaBytes(route.environmentId, path) as? CoreValueResult.Success)?.value?.bytes
                            }
                            bytes?.let { raw ->
                                val savedFile = if (!isDeviceMediaUri(path)) {
                                    withContext(Dispatchers.IO) { UnifiedMediaCache.putDiskBytes(diskKey, raw) }
                                } else {
                                    null
                                }
                                withContext(Dispatchers.Default) {
                                    decodeBoundedMediaBitmap(bytes = raw, targetWidthPx = bucketWidth)?.also { decoded ->
                                        UnifiedMediaCache.putMemory(
                                            memKey,
                                            CachedDecodedMedia.Raster(
                                                bitmap = null,
                                                imageBitmap = decoded.image,
                                                byteCount = decoded.byteCount,
                                                diskFile = savedFile,
                                            ),
                                        )
                                    }?.image
                                }
                            }
                        }
                }
            }
        }
    }

    val canOpenProviderSettings = navigator.canOpen(GoatRouteName.SettingsProviderAccounts)
    MediaStudioContent(
        controller = controller,
        hostCalls = routedHostCalls,
        loadBitmap = loadBitmap,
        canOpenProviderSettings = canOpenProviderSettings,
        relayedNotice = relayedNotice,
        onOpenProviderSettings = {
            val target = GoatRoute.settingsPageRoute(GoatRouteName.SettingsProviderAccounts)
            if (target != null && navigator.canOpen(GoatRouteName.SettingsProviderAccounts)) {
                navigator.openSettings(target)
            }
        },
        onBack = { navigator.goBack() },
    )
}

@Composable
private fun MediaConnectHostEmpty(onBack: () -> Unit) {
    val colors = GoatTheme.colors
    val canvasColor = if (colors.isDark) colors.screen else colors.card
    Column(
        modifier = Modifier
            .fillMaxSize()
            .background(canvasColor)
            .statusBarsPadding(),
    ) {
        DomainHeader(
            title = stringResource(R.string.a8_media_title),
            onBack = onBack,
            showBottomBorder = true,
        )
        Column(
            modifier = Modifier
                .weight(1f)
                .fillMaxWidth()
                .padding(horizontal = 24.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(12.dp, Alignment.CenterVertically),
        ) {
            Box(
                modifier = Modifier
                    .size(48.dp)
                    .clip(RoundedCornerShape(16.dp))
                    .background(colors.groupedCard)
                    .border(1.dp, colors.border, RoundedCornerShape(16.dp)),
                contentAlignment = Alignment.Center,
            ) {
                Icon(
                    imageVector = Icons.Outlined.Photo,
                    contentDescription = null,
                    tint = colors.foregroundMuted,
                    modifier = Modifier.size(24.dp),
                )
            }
            Text(
                stringResource(R.string.a8_media_connect_host_title),
                style = MaterialTheme.typography.titleMedium,
                color = colors.foreground,
            )
            Text(
                text = stringResource(R.string.a8_media_connect_host_message),
                style = MaterialTheme.typography.bodyMedium,
                color = colors.foregroundMuted,
                textAlign = TextAlign.Center,
            )
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun MediaStudioContent(
    controller: MediaStudioController,
    hostCalls: si.goat.mobile.core.media.MediaHostCalls,
    loadBitmap: suspend (String, Int) -> ImageBitmap?,
    canOpenProviderSettings: Boolean,
    onOpenProviderSettings: () -> Unit,
    onBack: () -> Unit,
    /** Set for a computer reached through another one: says what needs a direct pairing, and those controls are gone. */
    relayedNotice: String? = null,
) {
    val colors = GoatTheme.colors
    val relayed = relayedNotice != null
    val setDraft: ((MediaStudioDraft) -> MediaStudioDraft) -> Unit = { update ->
        controller.setDraft { cur -> if (relayed) relayedMediaDraft(update(cur)) else update(cur) }
    }
    val density = LocalDensity.current
    val screenWidthDp = LocalConfiguration.current.screenWidthDp
    val lifecycleOwner = LocalLifecycleOwner.current
    val state by controller.state.collectAsStateWithLifecycle()
    val capabilities by controller.capabilities.collectAsStateWithLifecycle()
    val draft by controller.draft.collectAsStateWithLifecycle()

    var viewerId by remember { mutableStateOf<String?>(null) }
    var picking by remember { mutableStateOf(false) }
    var providersOpen by remember { mutableStateOf(false) }
    var activeOption by remember { mutableStateOf<MediaOptionKind?>(null) }
    var maskEditorOpen by remember { mutableStateOf(false) }

    LaunchedEffect(controller, lifecycleOwner) {
        if (relayed) setDraft { it }
        lifecycleOwner.repeatOnLifecycle(Lifecycle.State.STARTED) {
            if (controller.capabilities.value.status == MediaCapabilitiesStatus.IDLE) {
                controller.loadCapabilities()
            }
            if (controller.state.value.status == MediaLibraryStatus.IDLE) {
                controller.refresh()
            } else {
                controller.refreshIfStale()
            }
            while (true) {
                delay(60_000L)
                controller.refreshIfStale()
            }
        }
    }

    BackHandler(enabled = picking) { picking = false }

    val hasProviders = (capabilities.data?.providers?.size ?: 0) > 0
    val isFiltered = state.filter != MediaLibraryFilter.ALL
    val gridState = rememberLazyStaggeredGridState()
    val uiScope = rememberCoroutineScope()
    val pullState = rememberPullToRefreshState()

    val shouldLoadMore by remember(gridState, state.nextCursor, state.items.size) {
        derivedStateOf {
            if (state.items.isEmpty()) return@derivedStateOf false
            val layoutInfo = gridState.layoutInfo
            val lastVisible = layoutInfo.visibleItemsInfo.lastOrNull()?.index ?: -1
            shouldTriggerMediaPagination(
                lastVisibleIndex = lastVisible,
                totalItemsCount = layoutInfo.totalItemsCount,
                hasNextCursor = state.nextCursor != null,
            )
        }
    }

    LaunchedEffect(shouldLoadMore, state.nextCursor) {
        if (shouldLoadMore) {
            controller.loadMore()
        }
    }

    val refThumbWidthPx = remember(density) { with(density) { 64.dp.roundToPx() } }
    val viewerWidthPx = remember(density, screenWidthDp) {
        with(density) { (screenWidthDp.coerceAtLeast(360).dp * 2).roundToPx() }.coerceAtMost(2048)
    }

    val canvasColor = if (colors.isDark) colors.screen else colors.card
    Box(
        modifier = Modifier
            .fillMaxSize()
            .background(canvasColor),
    ) {
        Column(
            modifier = Modifier
                .fillMaxSize()
                .statusBarsPadding(),
        ) {
            DomainHeader(
                title = stringResource(if (picking) R.string.a8_media_choose_image else R.string.a8_media_title),
                onBack = { if (picking) picking = false else onBack() },
                showBottomBorder = true,
                trailing = {
                    if (picking) {
                        DomainHeaderIconButton(
                            icon = Icons.Filled.Close,
                            contentDescription = stringResource(R.string.a8_media_cancel),
                            onClick = { picking = false },
                        )
                    } else if (hasProviders && !relayed) {
                        DomainHeaderIconButton(
                            icon = Icons.Rounded.Tune,
                            contentDescription = stringResource(R.string.a8_media_providers),
                            onClick = { providersOpen = true },
                        )
                    }
                },
            )
            relayedNotice?.let { notice ->
                Text(
                    text = notice,
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                    modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 8.dp),
                )
            }

            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .horizontalScroll(rememberScrollState())
                    .padding(horizontal = 16.dp, vertical = 10.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                MediaLibraryFilter.entries.forEach { filter ->
                    val isSelected = state.filter == filter
                    Surface(
                        shape = CircleShape,
                        color = if (isSelected) {
                            if (colors.isDark) colors.groupedCard else colors.card
                        } else {
                            canvasColor.copy(alpha = 0f)
                        },
                        border = BorderStroke(
                            1.dp,
                            if (isSelected) colors.foreground else canvasColor.copy(alpha = 0f),
                        ),
                        modifier = Modifier
                            .clip(CircleShape)
                            .clickable(role = Role.Button) {
                                if (isSelected) {
                                    uiScope.launch { gridState.animateScrollToItem(0) }
                                } else {
                                    controller.setFilter(filter)
                                }
                            }
                            .semantics { selected = isSelected },
                    ) {
                        Text(
                            text = stringResource(filter.labelRes()),
                            style = MaterialTheme.typography.bodyMedium.copy(
                                fontWeight = if (isSelected) FontWeight.SemiBold else FontWeight.Normal,
                            ),
                            color = if (isSelected) colors.foreground else colors.foregroundMuted,
                            modifier = Modifier.padding(horizontal = 14.dp, vertical = 8.dp),
                        )
                    }
                }
            }

            BoxWithConstraints(
                modifier = Modifier
                    .weight(1f)
                    .fillMaxWidth()
                    .pullToRefresh(
                        isRefreshing = state.isRefreshing,
                        state = pullState,
                        onRefresh = { controller.pullRefresh() },
                    ),
            ) {
                val tileWidthPx = remember(maxWidth, density) {
                    val colWidth = ((maxWidth - 32.dp - 8.dp) / 2f).coerceAtLeast(80.dp)
                    with(density) { colWidth.roundToPx() }
                }
                val loadTileBitmap: suspend (String) -> ImageBitmap? = remember(loadBitmap, tileWidthPx) {
                    { path -> loadBitmap(path, tileWidthPx) }
                }

                LazyVerticalStaggeredGrid(
                    columns = StaggeredGridCells.Fixed(2),
                    state = gridState,
                    contentPadding = PaddingValues(start = 16.dp, end = 16.dp, bottom = 16.dp),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalItemSpacing = 8.dp,
                    modifier = Modifier.fillMaxSize(),
                ) {
                    if (state.pending.isNotEmpty()) {
                        items(
                            items = state.pending,
                            key = { "pending:${it.id}" },
                            contentType = { "pending" },
                        ) { job ->
                            PendingJobTile(
                                job = job,
                                onCancel = { controller.cancel(job.id) },
                                onRetry = { controller.retry(job.id) },
                                onDismiss = { controller.dismiss(job.id) },
                                modifier = Modifier.fillMaxWidth(),
                            )
                        }
                    }

                    if (state.status == MediaLibraryStatus.ERROR || state.error != null) {
                        item(
                            key = "error",
                            span = StaggeredGridItemSpan.FullLine,
                            contentType = "error",
                        ) {
                            MediaLoadErrorCard(onRetry = { controller.refresh() })
                        }
                    }

                    if ((state.status == MediaLibraryStatus.LOADING || state.status == MediaLibraryStatus.IDLE) && state.items.isEmpty()) {
                        item(
                            key = "skeleton",
                            span = StaggeredGridItemSpan.FullLine,
                            contentType = "skeleton",
                        ) {
                            StudioSkeletonGrid()
                        }
                    }

                    if (state.status == MediaLibraryStatus.READY && state.items.isEmpty() && state.pending.isEmpty()) {
                        item(
                            key = "empty",
                            span = StaggeredGridItemSpan.FullLine,
                            contentType = "empty",
                        ) {
                            MediaLibraryEmptyView(
                                isFiltered = isFiltered,
                                onShowAll = { controller.setFilter(MediaLibraryFilter.ALL) },
                                onSelectStarter = { prompt -> setDraft { it.copy(prompt = prompt) } },
                            )
                        }
                    }

                    if (state.items.isNotEmpty()) {
                        items(
                            items = state.items,
                            key = { "item:${it.id}" },
                            contentType = { it.kind },
                        ) { item ->
                            MediaMasonryTile(
                                item = item,
                                loadBitmap = loadTileBitmap,
                                onClick = {
                                    if (picking) {
                                        setDraft { cur ->
                                            mediaStudioDraftFromItem(cur, item, MediaStudioItemIntent.REFERENCE)
                                        }
                                        picking = false
                                    } else {
                                        viewerId = item.id
                                    }
                                },
                            )
                        }
                    }
                }
                PullToRefreshDefaults.Indicator(
                    state = pullState,
                    isRefreshing = state.isRefreshing,
                    modifier = Modifier.align(Alignment.TopCenter),
                )
            }

            MediaPromptCapsule(
                draft = draft,
                capabilities = capabilities.data,
                canConnectKey = !relayed && (hasProviders || canOpenProviderSettings),
                loadThumbnail = { path -> loadBitmap(path, refThumbWidthPx) },
                onUpdateDraft = setDraft,
                onGenerate = controller::generate,
                onAddReferenceBytes = controller::addReferenceBytes,
                onConnectKey = {
                    if (hasProviders) providersOpen = true else onOpenProviderSettings()
                },
                onPickFromLibrary = {
                    controller.setFilter(MediaLibraryFilter.IMAGES)
                    picking = true
                },
                onOpenOption = { activeOption = it },
                onOpenMaskEditor = { maskEditorOpen = true },
                onClearMask = controller::clearMask,
                imagesOnly = relayed,
            )
        }

        val maskSourcePreview = draft.references.firstOrNull()?.let { it.previewUrl ?: it.path }
        LaunchedEffect(maskEditorOpen, maskSourcePreview) {
            if (maskEditorOpen && maskSourcePreview == null) {
                maskEditorOpen = false
            }
        }
        if (maskEditorOpen && maskSourcePreview != null) {
            MediaMaskCanvasOverlay(
                sourcePreviewPath = maskSourcePreview,
                loadBitmap = { path -> loadBitmap(path, viewerWidthPx) },
                onCancel = { maskEditorOpen = false },
                onExportMask = controller::uploadMaskBytes,
            )
        }

        activeOption?.let { option ->
            MediaOptionsSheet(
                draft = draft,
                capabilities = capabilities.data,
                option = option,
                onUpdateDraft = setDraft,
                onClose = { activeOption = null },
            )
        }

        if (providersOpen && !relayed) {
            MediaProvidersSheet(
                capabilities = capabilities.data,
                onToggleProvider = controller::toggleProvider,
                onSaveKey = controller::saveProviderKey,
                onDeleteKey = controller::deleteProviderKey,
                onClose = { providersOpen = false },
            )
        }

        viewerId?.let { openId ->
            MediaViewerOverlay(
                environmentId = controller.environmentId,
                items = state.items,
                initialId = openId,
                capabilities = capabilities.data,
                hostCalls = hostCalls,
                findItem = { id -> controller.state.value.items.firstOrNull { it.id == id } },
                loadMediaBitmap = { path -> loadBitmap(path, viewerWidthPx) },
                onClose = { viewerId = null },
                onToggleSaved = if (relayed) null else { item -> controller.setSaved(item.id, !item.saved) },
                onDelete = if (relayed) null else { item -> controller.remove(item.id) },
                onEdit = if (relayed) {
                    null
                } else {
                    { item ->
                        setDraft { cur -> mediaStudioDraftFromItem(cur, item, MediaStudioItemIntent.EDIT) }
                        viewerId = null
                    }
                },
                onReuse = { item ->
                    setDraft { cur -> mediaStudioDraftFromItem(cur, item, MediaStudioItemIntent.REUSE) }
                    viewerId = null
                },
            )
        }
    }
}

@Composable
private fun MediaLoadErrorCard(onRetry: () -> Unit) {
    val colors = GoatTheme.colors
    Surface(
        shape = RoundedCornerShape(16.dp),
        color = colors.groupedCard,
        border = BorderStroke(1.dp, colors.border),
        modifier = Modifier
            .fillMaxWidth()
            .padding(vertical = 8.dp),
    ) {
        Column(
            modifier = Modifier.padding(horizontal = 20.dp, vertical = 24.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Icon(
                imageVector = Icons.Outlined.WarningAmber,
                contentDescription = null,
                tint = colors.foregroundMuted,
                modifier = Modifier.size(22.dp),
            )
            Text(
                stringResource(R.string.a8_media_load_failed),
                style = MaterialTheme.typography.titleMedium,
                color = colors.foreground,
            )
            Text(
                text = stringResource(R.string.a8_media_load_failed_message),
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
                textAlign = TextAlign.Center,
            )
            Surface(
                shape = CircleShape,
                color = colors.card,
                border = BorderStroke(1.dp, colors.border),
                modifier = Modifier
                    .clip(CircleShape)
                    .clickable(role = Role.Button, onClick = onRetry),
            ) {
                Text(
                    text = stringResource(R.string.a8_media_retry),
                    style = MaterialTheme.typography.labelMedium,
                    color = colors.foreground,
                    modifier = Modifier.padding(horizontal = 16.dp, vertical = 10.dp),
                )
            }
        }
    }
}
