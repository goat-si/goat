package si.goat.mobile.features.richcontent.media

import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.core.media.DirectDiskRichMediaHost
import si.goat.mobile.core.media.MessageAttachmentRef
import si.goat.mobile.features.media.studio.UnifiedMediaCache
import si.goat.mobile.features.media.studio.attachmentMediaCacheKey
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

private val COLLAGE_MAX_WIDTH = 320.dp
private val COLLAGE_SINGLE_RADIUS = 18.dp
private val COLLAGE_MULTI_RADIUS = 20.dp
private val COLLAGE_PAIR_HEIGHT = 192.dp
private val COLLAGE_GRID_ROW_HEIGHT = 96.dp
private val COLLAGE_GAP = 1.dp

internal enum class CollageTileRenderState {
    LOADING,
    RASTER,
    SVG,
    FAILED,
}

internal fun resolveCollageTileState(
    hasScope: Boolean,
    decoded: DecodedMedia?,
    loading: Boolean,
): CollageTileRenderState = when {
    !hasScope -> CollageTileRenderState.FAILED
    decoded is DecodedMedia.Failed && !loading -> CollageTileRenderState.FAILED
    decoded is DecodedMedia.Raster -> CollageTileRenderState.RASTER
    decoded is DecodedMedia.Svg -> CollageTileRenderState.SVG
    else -> CollageTileRenderState.LOADING
}

internal fun resolveCollageNaturalAspectRatio(decoded: DecodedMedia?): Float {
    val rawRatio = when (decoded) {
        is DecodedMedia.Raster ->
            if (decoded.bitmap.height > 0) decoded.bitmap.width.toFloat() / decoded.bitmap.height.toFloat() else null
        is DecodedMedia.Svg ->
            resolveSvgIntrinsicSize(decoded.xml)?.let {
                if (it.height > 0f) it.width / it.height else null
            }
        else -> null
    }
    return clampImageAspectRatio(rawRatio)
}

/**
 * Hairline image collage for message attachments (`features/threads/MessageImageCollage.tsx` and
 * `features/threads/MessageAttachmentImage.tsx`):
 * - 1 image: bounded natural aspect ratio (0.6-2.0), 18dp corners
 * - 2 images: 2-up 192dp side-by-side split, 20dp corners
 * - 3 images: 3:2 left tall tile + 2 stacked right tiles (192dp), 20dp corners
 * - 4+ images: 2-column 96dp rows (odd last spans full width), 20dp corners
 */
@Composable
internal fun MessageImageCollage(
    images: List<MessageAttachmentRef>,
    scope: RichContentScope?,
    decodedTiles: MutableMap<String, DecodedMedia>,
    onOpenIndex: (Int) -> Unit,
    modifier: Modifier = Modifier,
) {
    val mode = resolveCollageLayoutMode(images.size)
    when (mode) {
        CollageLayoutMode.SINGLE -> {
            val first = images.firstOrNull() ?: return
            Box(
                modifier = modifier
                    .widthIn(max = COLLAGE_MAX_WIDTH)
                    .fillMaxWidth()
                    .clip(RoundedCornerShape(COLLAGE_SINGLE_RADIUS)),
            ) {
                MessageAttachmentImageTile(
                    attachment = first,
                    scope = scope,
                    naturalAspectRatio = true,
                    decodedTiles = decodedTiles,
                    onPress = { onOpenIndex(0) },
                    modifier = Modifier.fillMaxWidth(),
                )
            }
        }

        CollageLayoutMode.PAIR -> {
            Row(
                modifier = modifier
                    .widthIn(max = COLLAGE_MAX_WIDTH)
                    .fillMaxWidth()
                    .height(COLLAGE_PAIR_HEIGHT)
                    .clip(RoundedCornerShape(COLLAGE_MULTI_RADIUS)),
                horizontalArrangement = Arrangement.spacedBy(COLLAGE_GAP),
            ) {
                images.forEachIndexed { index, attachment ->
                    MessageAttachmentImageTile(
                        attachment = attachment,
                        scope = scope,
                        naturalAspectRatio = false,
                        decodedTiles = decodedTiles,
                        onPress = { onOpenIndex(index) },
                        modifier = Modifier
                            .weight(1f)
                            .fillMaxHeight(),
                    )
                }
            }
        }

        CollageLayoutMode.TRIPLE -> {
            val primary = images.getOrNull(0) ?: return
            val topRight = images.getOrNull(1) ?: return
            val bottomRight = images.getOrNull(2) ?: return
            Row(
                modifier = modifier
                    .widthIn(max = COLLAGE_MAX_WIDTH)
                    .fillMaxWidth()
                    .height(COLLAGE_PAIR_HEIGHT)
                    .clip(RoundedCornerShape(COLLAGE_MULTI_RADIUS)),
                horizontalArrangement = Arrangement.spacedBy(COLLAGE_GAP),
            ) {
                MessageAttachmentImageTile(
                    attachment = primary,
                    scope = scope,
                    naturalAspectRatio = false,
                    decodedTiles = decodedTiles,
                    onPress = { onOpenIndex(0) },
                    modifier = Modifier
                        .weight(3f)
                        .fillMaxHeight(),
                )
                Column(
                    modifier = Modifier
                        .weight(2f)
                        .fillMaxHeight(),
                    verticalArrangement = Arrangement.spacedBy(COLLAGE_GAP),
                ) {
                    MessageAttachmentImageTile(
                        attachment = topRight,
                        scope = scope,
                        naturalAspectRatio = false,
                        decodedTiles = decodedTiles,
                        onPress = { onOpenIndex(1) },
                        modifier = Modifier
                            .weight(1f)
                            .fillMaxWidth(),
                    )
                    MessageAttachmentImageTile(
                        attachment = bottomRight,
                        scope = scope,
                        naturalAspectRatio = false,
                        decodedTiles = decodedTiles,
                        onPress = { onOpenIndex(2) },
                        modifier = Modifier
                            .weight(1f)
                            .fillMaxWidth(),
                    )
                }
            }
        }

        CollageLayoutMode.GRID -> {
            val rows = remember(images) { partitionCollageGridRows(images) }
            Column(
                modifier = modifier
                    .widthIn(max = COLLAGE_MAX_WIDTH)
                    .fillMaxWidth()
                    .clip(RoundedCornerShape(COLLAGE_MULTI_RADIUS)),
                verticalArrangement = Arrangement.spacedBy(COLLAGE_GAP),
            ) {
                var globalIndex = 0
                rows.forEach { row ->
                    val rowStartIndex = globalIndex
                    globalIndex += row.size
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .height(COLLAGE_GRID_ROW_HEIGHT),
                        horizontalArrangement = Arrangement.spacedBy(COLLAGE_GAP),
                    ) {
                        row.forEachIndexed { offset, attachment ->
                            val itemIndex = rowStartIndex + offset
                            MessageAttachmentImageTile(
                                attachment = attachment,
                                scope = scope,
                                naturalAspectRatio = false,
                                decodedTiles = decodedTiles,
                                onPress = { onOpenIndex(itemIndex) },
                                modifier = Modifier
                                    .weight(1f)
                                    .fillMaxHeight(),
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun MessageAttachmentImageTile(
    attachment: MessageAttachmentRef,
    scope: RichContentScope?,
    naturalAspectRatio: Boolean,
    decodedTiles: MutableMap<String, DecodedMedia>,
    onPress: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val context = LocalContext.current
    val decodeDispatcher = LocalMediaDecodeDispatcher.current
    val cacheKey = remember(scope?.host, scope?.environmentId, scope?.threadId, attachment.attachmentId) {
        scope?.let {
            UnifiedMediaCache.initCacheDir(context.applicationContext.cacheDir)
            "${richMediaHostScopeTag(it.host)}:${attachmentMediaCacheKey(it.environmentId, it.threadId, attachment.attachmentId)}"
        }
    }
    var retryRevision by remember(attachment.attachmentId) { mutableIntStateOf(0) }
    val cachedOnMount = remember(cacheKey) {
        cacheKey?.let(::lookupUnifiedDecodedMedia)?.also { hit ->
            decodedTiles[attachment.attachmentId] = hit
        }
    }
    var loading by remember(attachment.attachmentId, scope?.environmentId, cacheKey) {
        mutableStateOf(scope != null && cachedOnMount == null)
    }
    val decoded = decodedTiles[attachment.attachmentId] ?: cachedOnMount

    LaunchedEffect(attachment.attachmentId, scope?.environmentId, scope?.threadId, cacheKey, retryRevision) {
        if (scope == null || cacheKey == null) {
            loading = false
            return@LaunchedEffect
        }
        if (retryRevision == 0) {
            val hit = lookupUnifiedDecodedMedia(cacheKey)
            if (hit != null) {
                decodedTiles[attachment.attachmentId] = hit
                loading = false
                return@LaunchedEffect
            }
        }
        loading = true
        val directHost = scope.host as? DirectDiskRichMediaHost
        val loaded = loadAndDecodeCachedMedia(
            cacheKey = cacheKey,
            fallbackName = attachment.name,
            fallbackMimeType = attachment.mimeType.ifBlank { "image/png" },
            dispatcher = decodeDispatcher,
            bypassCache = retryRevision > 0,
            directDiskFetch = directHost?.let { host ->
                { sink ->
                    host.fetchThreadAttachmentToFile(
                        scope.environmentId,
                        scope.threadId,
                        attachment.attachmentId,
                        sink,
                    )
                }
            },
            load = {
                scope.host.loadThreadAttachment(
                    scope.environmentId,
                    scope.threadId,
                    attachment.attachmentId,
                )
            },
        )
        decodedTiles[attachment.attachmentId] = loaded
        loading = false
    }

    val ratioModifier = if (naturalAspectRatio) {
        Modifier.aspectRatio(resolveCollageNaturalAspectRatio(decoded))
    } else {
        Modifier
    }

    Box(
        modifier = modifier
            .then(ratioModifier)
            .background(colors.groupedCard),
        contentAlignment = Alignment.Center,
    ) {
        when (resolveCollageTileState(hasScope = scope != null, decoded = decoded, loading = loading)) {
            CollageTileRenderState.FAILED -> {
                val isRetrying = loading && retryRevision > 0
                val retryNamedA11y = stringResource(R.string.action_retry_named_a11y, attachment.name)
                Column(
                    horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.spacedBy(2.dp, Alignment.CenterVertically),
                    modifier = Modifier.padding(horizontal = 8.dp, vertical = 6.dp),
                ) {
                    Text(
                        text = stringResource(R.string.media_image_unavailable),
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        textAlign = TextAlign.Center,
                    )
                    if (scope != null) {
                        TextButton(
                            onClick = { retryRevision++ },
                            enabled = !isRetrying,
                            modifier = Modifier
                                .heightIn(min = GoatTokens.MinTouchTarget)
                                .semantics { contentDescription = retryNamedA11y },
                        ) {
                            Text(
                                text = stringResource(
                                    if (isRetrying) R.string.common_retrying else R.string.action_retry,
                                ),
                                style = MaterialTheme.typography.labelMedium,
                                color = colors.foreground,
                            )
                        }
                    }
                }
            }

            CollageTileRenderState.RASTER -> {
                val raster = decoded as DecodedMedia.Raster
                Image(
                    bitmap = raster.imageBitmap,
                    contentDescription = stringResource(R.string.action_open_named, attachment.name),
                    contentScale = ContentScale.Crop,
                    modifier = Modifier
                        .fillMaxSize()
                        .clickable(role = Role.Image, onClick = onPress),
                )
            }

            CollageTileRenderState.SVG -> {
                val svg = decoded as DecodedMedia.Svg
                val openNamedA11y = stringResource(R.string.action_open_named, attachment.name)
                Box(modifier = Modifier.fillMaxSize()) {
                    LockedDownSvgView(
                        svgXml = svg.xml,
                        contentDescriptionText = "",
                        modifier = Modifier.fillMaxSize(),
                    )
                    Box(
                        modifier = Modifier
                            .fillMaxSize()
                            .clickable(role = Role.Image, onClick = onPress)
                            .semantics { contentDescription = openNamedA11y },
                    )
                }
            }

            CollageTileRenderState.LOADING -> {
                val loadingNamedA11y = stringResource(R.string.common_loading_named, attachment.name)
                CircularProgressIndicator(
                    color = colors.foregroundMuted,
                    strokeWidth = 2.dp,
                    modifier = Modifier
                        .size(22.dp)
                        .semantics { contentDescription = loadingNamedA11y },
                )
            }
        }
    }
}
