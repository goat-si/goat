package si.goat.mobile.features.media.studio

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.displayCutoutPadding
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.pager.HorizontalPager
import androidx.compose.foundation.pager.rememberPagerState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Star
import androidx.compose.material.icons.outlined.ContentCopy
import androidx.compose.material.icons.outlined.Delete
import androidx.compose.material.icons.outlined.Edit
import androidx.compose.material.icons.outlined.Info
import androidx.compose.material.icons.outlined.Share
import androidx.compose.material.icons.outlined.StarBorder
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.Repeat
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import java.text.DateFormat
import java.util.Date
import kotlin.math.abs
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import si.goat.mobile.R
import si.goat.mobile.core.media.MediaCapabilitiesResponse
import si.goat.mobile.core.media.MediaHostCalls
import si.goat.mobile.core.media.MediaKind
import si.goat.mobile.core.media.MediaLibraryItem
import si.goat.mobile.features.richcontent.media.darkOverlayBackground

/**
 * Fullscreen Media viewer ported 1:1 from
 * `apps/mobile/src/features/media-gen/MobileMediaViewer.tsx`.
 */
@Composable
fun MediaViewerOverlay(
    environmentId: String,
    items: List<MediaLibraryItem>,
    initialId: String,
    capabilities: MediaCapabilitiesResponse?,
    hostCalls: MediaHostCalls,
    findItem: (String) -> MediaLibraryItem?,
    loadMediaBitmap: suspend (String) -> ImageBitmap?,
    onClose: () -> Unit,
    /** Null where this computer's library cannot be changed from here, which hides the button. */
    onToggleSaved: ((MediaLibraryItem) -> Unit)?,
    onDelete: ((MediaLibraryItem) -> Unit)?,
    onEdit: ((MediaLibraryItem) -> Unit)?,
    onReuse: (MediaLibraryItem) -> Unit,
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val initialIndex = remember(initialId, items) {
        items.indexOfFirst { it.id == initialId }.coerceAtLeast(0)
    }
    val pagerState = rememberPagerState(initialPage = initialIndex, pageCount = { items.size })
    var infoOpen by remember { mutableStateOf(false) }
    var showBefore by remember { mutableStateOf(false) }
    var copied by remember { mutableStateOf(false) }
    var zoomedKey by remember { mutableStateOf<String?>(null) }
    var deleteConfirmItem by remember { mutableStateOf<MediaLibraryItem?>(null) }
    var errorAlert by remember { mutableStateOf<Pair<Int, Int>?>(null) }
    var dismissDragY by remember { mutableFloatStateOf(0f) }

    val safeIndex = pagerState.currentPage.coerceIn(0, (items.size - 1).coerceAtLeast(0))
    val current = items.getOrNull(safeIndex)
    val source = current?.sourceItemId?.let(findItem)
    val currentKey = current?.let { item ->
        val shown = if (showBefore && source != null) source else item
        "${item.id}-${shown.id}"
    }

    LaunchedEffect(pagerState.currentPage) {
        showBefore = false
        zoomedKey = null
    }

    LaunchedEffect(copied) {
        if (copied) {
            delay(1500L)
            copied = false
        }
    }

    BackHandler {
        when {
            deleteConfirmItem != null -> deleteConfirmItem = null
            errorAlert != null -> errorAlert = null
            else -> onClose()
        }
    }

    val density = LocalDensity.current
    val dismissThresholdPx = with(density) { MediaStudioMotion.DISMISS_THRESHOLD_DP.dp.toPx() }
    val backdropRangePx = with(density) { MediaStudioMotion.DISMISS_BACKDROP_RANGE_DP.dp.toPx() }
    val dragProgress = (abs(dismissDragY) / backdropRangePx).coerceIn(0f, 1f)
    val backdropAlpha = 1f - 0.8f * dragProgress
    val chromeAlpha = (1f - abs(dismissDragY) / with(density) { 120.dp.toPx() }).coerceIn(0f, 1f)
    val stageScale = 1f - MediaStudioMotion.DISMISS_MAX_SCALE_DROP * dragProgress

    Box(modifier = Modifier.fillMaxSize()) {
        Box(
            modifier = Modifier
                .fillMaxSize()
                .darkOverlayBackground(Color.Black.copy(alpha = backdropAlpha)),
        )
        Column(
            modifier = Modifier
                .fillMaxSize()
                .statusBarsPadding()
                .navigationBarsPadding()
                .displayCutoutPadding(),
        ) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .graphicsLayer { alpha = chromeAlpha }
                    .padding(horizontal = 8.dp, vertical = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                ViewerIconButton(label = stringResource(R.string.a8_media_close), icon = Icons.Filled.Close, onClick = onClose)
                ViewerIconButton(
                    label = stringResource(R.string.a8_media_info),
                    icon = Icons.Outlined.Info,
                    selected = infoOpen,
                    onClick = { infoOpen = !infoOpen },
                )
            }

            if (source != null) {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .graphicsLayer { alpha = chromeAlpha }
                        .padding(bottom = 8.dp),
                    horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterHorizontally),
                ) {
                    BeforeAfterPill(
                        label = stringResource(R.string.a8_media_before),
                        selected = showBefore,
                        onClick = {
                            showBefore = true
                            zoomedKey = null
                        },
                    )
                    BeforeAfterPill(
                        label = stringResource(R.string.a8_media_after),
                        selected = !showBefore,
                        onClick = {
                            showBefore = false
                            zoomedKey = null
                        },
                    )
                }
            }

            Box(
                modifier = Modifier
                    .weight(1f)
                    .fillMaxWidth()
                    .graphicsLayer {
                        translationY = dismissDragY
                        scaleX = stageScale
                        scaleY = stageScale
                    },
            ) {
                HorizontalPager(
                    state = pagerState,
                    userScrollEnabled = currentKey == null || zoomedKey != currentKey,
                    beyondViewportPageCount = 1,
                    modifier = Modifier.fillMaxSize(),
                ) { page ->
                    val pageItem = items[page]
                    val displayed = if (page == safeIndex && showBefore && source != null) source else pageItem
                    val key = "${pageItem.id}-${displayed.id}"
                    ViewerMediaPage(
                        item = displayed,
                        active = page == safeIndex && deleteConfirmItem == null && errorAlert == null,
                        environmentId = environmentId,
                        hostCalls = hostCalls,
                        loadMediaBitmap = loadMediaBitmap,
                        onZoomChanged = { zoomed ->
                            zoomedKey = if (zoomed) key else if (zoomedKey == key) null else zoomedKey
                        },
                        onVerticalDrag = { deltaY -> dismissDragY += deltaY },
                        onVerticalDragEnd = {
                            if (abs(dismissDragY) > dismissThresholdPx) onClose() else dismissDragY = 0f
                        },
                    )
                }
            }

            if (infoOpen && current != null) {
                ViewerInfoPanel(current = current, capabilities = capabilities)
            }

            if (current != null) {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .graphicsLayer { alpha = chromeAlpha }
                        .padding(horizontal = 8.dp, vertical = 6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceEvenly,
                ) {
                    ViewerIconButton(
                        label = stringResource(R.string.a8_media_share),
                        icon = Icons.Outlined.Share,
                        onClick = {
                            scope.launch {
                                shareMediaItem(context, hostCalls, environmentId, current)
                                    .onFailure {
                                        errorAlert = R.string.a8_media_unable_to_share to R.string.a8_media_please_try_again
                                    }
                            }
                        },
                    )
                    if (onToggleSaved != null) {
                        ViewerIconButton(
                            label = stringResource(R.string.a8_media_favorite),
                            icon = if (current.saved) Icons.Filled.Star else Icons.Outlined.StarBorder,
                            selected = current.saved,
                            onClick = { onToggleSaved(current) },
                        )
                    }
                    if (onEdit != null && current.kind == MediaKind.IMAGE) {
                        ViewerIconButton(
                            label = stringResource(R.string.a8_media_mode_edit),
                            icon = Icons.Outlined.Edit,
                            onClick = { onEdit(current) },
                        )
                    }
                    ViewerIconButton(
                        label = stringResource(R.string.a8_media_reuse),
                        icon = Icons.Rounded.Repeat,
                        onClick = { onReuse(current) },
                    )
                    ViewerIconButton(
                        label = stringResource(if (copied) R.string.a8_media_copied else R.string.a8_media_copy),
                        icon = if (copied) Icons.Rounded.Check else Icons.Outlined.ContentCopy,
                        onClick = {
                            val ok = copyPromptToClipboard(context, current.prompt)
                            if (ok) {
                                copied = true
                            } else {
                                errorAlert = R.string.a8_media_unable_to_copy to R.string.a8_media_please_try_again
                            }
                        },
                    )
                    if (onDelete != null) {
                        ViewerIconButton(
                            label = stringResource(R.string.a8_media_delete),
                            icon = Icons.Outlined.Delete,
                            onClick = { deleteConfirmItem = current },
                        )
                    }
                }
            }
        }

        deleteConfirmItem?.let { target ->
            ViewerConfirmDialog(
                title = stringResource(R.string.a8_media_delete_title),
                message = stringResource(R.string.a8_media_delete_message),
                confirmLabel = stringResource(R.string.a8_media_delete),
                destructive = true,
                onDismiss = { deleteConfirmItem = null },
                onConfirm = {
                    val idx = items.indexOfFirst { it.id == target.id }
                    val remainingAfter = items.size - 1
                    deleteConfirmItem = null
                    showBefore = false
                    onDelete?.invoke(target)
                    if (remainingAfter <= 0) {
                        onClose()
                    } else if (idx >= remainingAfter) {
                        scope.launch { pagerState.scrollToPage((remainingAfter - 1).coerceAtLeast(0)) }
                    }
                },
            )
        }

        errorAlert?.let { (titleRes, messageRes) ->
            ViewerConfirmDialog(
                title = stringResource(titleRes),
                message = stringResource(messageRes),
                confirmLabel = stringResource(R.string.a8_media_ok),
                destructive = false,
                showCancel = false,
                onDismiss = { errorAlert = null },
                onConfirm = { errorAlert = null },
            )
        }
    }
}

@Composable
private fun ViewerInfoPanel(
    current: MediaLibraryItem,
    capabilities: MediaCapabilitiesResponse?,
) {
    val modelLabel = remember(current, capabilities) {
        formatMobileMediaModelLabel(current.provider, current.model, capabilities)
    }
    val ratioDesc = formatMobileRatioDescriptorRes(current.aspectRatio)?.let { stringResource(it) }
    val ratioLabel = when {
        current.aspectRatio != null && ratioDesc != null -> "${current.aspectRatio} · $ratioDesc"
        else -> current.aspectRatio
    }
    val dimLabel = if (current.width != null && current.height != null) {
        "${current.width} × ${current.height}"
    } else {
        null
    }
    val dateLabel = remember(current.createdAtMs) {
        DateFormat.getDateInstance(DateFormat.MEDIUM).format(Date(current.createdAtMs))
    }
    val metadata = listOfNotNull(
        modelLabel.takeIf { it.isNotBlank() },
        ratioLabel?.takeIf { it.isNotBlank() },
        dimLabel,
        dateLabel,
    ).joinToString(" · ")

    Column(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp, vertical = 12.dp),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        SelectionContainer {
            Text(
                text = current.prompt,
                style = MaterialTheme.typography.bodyMedium,
                color = Color.White,
                maxLines = 6,
                overflow = TextOverflow.Ellipsis,
            )
        }
        if (metadata.isNotBlank()) {
            Text(
                text = metadata,
                style = MaterialTheme.typography.bodySmall,
                color = Color.White.copy(alpha = 0.7f),
            )
        }
    }
}

private fun copyPromptToClipboard(context: Context, prompt: String): Boolean = runCatching {
    val manager = context.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager
        ?: return@runCatching false
    manager.setPrimaryClip(ClipData.newPlainText(context.getString(R.string.a8_media_prompt), prompt))
    true
}.getOrDefault(false)
