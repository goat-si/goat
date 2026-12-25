package si.goat.mobile.features.richcontent.media

import android.graphics.drawable.Animatable
import android.graphics.drawable.Drawable
import android.os.Handler
import android.os.Looper
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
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
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.drawIntoCanvas
import androidx.compose.ui.graphics.nativeCanvas
import androidx.compose.ui.graphics.painter.Painter
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import java.io.File
import kotlin.math.roundToInt
import kotlinx.coroutines.withContext
import si.goat.mobile.R
import si.goat.mobile.core.media.DirectDiskRichMediaHost
import si.goat.mobile.core.media.MessageAttachmentRef
import si.goat.mobile.designsystem.components.rememberSystemReduceMotionEnabled
import si.goat.mobile.features.media.studio.MAX_FEED_DECODE_WIDTH_PX
import si.goat.mobile.features.media.studio.MediaDecodeTarget
import si.goat.mobile.features.media.studio.UnifiedMediaCache
import si.goat.mobile.features.media.studio.attachmentMediaCacheKey
import si.goat.mobile.features.media.studio.decodeAnimatedDrawable
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

private val COLLAGE_MAX_WIDTH = 320.dp
private val COLLAGE_SINGLE_RADIUS = 18.dp
private val COLLAGE_MULTI_RADIUS = 20.dp
private val COLLAGE_PAIR_HEIGHT = 192.dp
private val COLLAGE_GRID_ROW_HEIGHT = 96.dp
private val COLLAGE_GAP = 1.dp
private val UNCROPPED_RADIUS = 10.dp
private val UNCROPPED_GAP = 6.dp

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
 * Size, in dp, of an image shown whole: RN `resolveMarkdownImageDisplaySize` within 480 x 480, or a 16:9 frame while it
 * loads. Very narrow images get at least a touch target of space around them.
 */
internal fun resolveUncroppedImageSize(decoded: DecodedMedia?): MarkdownImageDisplaySize {
    val source = when (decoded) {
        is DecodedMedia.Raster -> decoded.bitmap.width.toFloat() to decoded.bitmap.height.toFloat()
        is DecodedMedia.Svg -> resolveSvgIntrinsicSize(decoded.xml)?.let { it.width to it.height }
        else -> null
    }
    val fitted = source?.let { (width, height) -> resolveMarkdownImageDisplaySize(width, height, MARKDOWN_IMAGE_MAX_WIDTH) }
        ?: return MarkdownImageDisplaySize(MARKDOWN_IMAGE_MAX_WIDTH, MARKDOWN_IMAGE_MAX_WIDTH * 9 / 16)
    val smallest = GoatTokens.MinTouchTarget.value
    return MarkdownImageDisplaySize(fitted.width.coerceAtLeast(smallest), fitted.height.coerceAtLeast(smallest))
}

/**
 * Hairline image collage for message attachments (`features/threads/MessageImageCollage.tsx` and
 * `features/threads/MessageAttachmentImage.tsx`):
 * - 1 image: bounded natural aspect ratio (0.6-2.0), 18dp corners
 * - 2 images: 2-up 192dp side-by-side split, 20dp corners
 * - 3 images: 3:2 left tall tile + 2 stacked right tiles (192dp), 20dp corners
 * - 4+ images: 2-column 96dp rows (odd last spans full width), 20dp corners
 *
 * [fitUncropped] stacks the images instead and shows each one whole, like the tool output images of
 * `features/threads/thread-work-log.tsx`.
 */
@Composable
internal fun MessageImageCollage(
    images: List<MessageAttachmentRef>,
    scope: RichContentScope?,
    decodedTiles: MutableMap<String, DecodedMedia>,
    onOpenIndex: (Int) -> Unit,
    modifier: Modifier = Modifier,
    fitUncropped: Boolean = false,
) {
    if (fitUncropped) {
        UncroppedImageStack(images, scope, decodedTiles, onOpenIndex, modifier)
        return
    }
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
                    // The tile is never flatter than 2:1, so 160dp is its smallest height.
                    decodeTarget = rememberFeedDecodeTarget(COLLAGE_MAX_WIDTH, COLLAGE_MAX_WIDTH / 2, cover = true),
                    frame = { decoded -> Modifier.aspectRatio(resolveCollageNaturalAspectRatio(decoded)) },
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
                        decodeTarget = rememberFeedDecodeTarget(COLLAGE_MAX_WIDTH / 2, COLLAGE_PAIR_HEIGHT, cover = true),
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
            val sideTarget = rememberFeedDecodeTarget(COLLAGE_MAX_WIDTH * 0.4f, COLLAGE_PAIR_HEIGHT / 2, cover = true)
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
                    decodeTarget = rememberFeedDecodeTarget(COLLAGE_MAX_WIDTH * 0.6f, COLLAGE_PAIR_HEIGHT, cover = true),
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
                        decodeTarget = sideTarget,
                        decodedTiles = decodedTiles,
                        onPress = { onOpenIndex(1) },
                        modifier = Modifier
                            .weight(1f)
                            .fillMaxWidth(),
                    )
                    MessageAttachmentImageTile(
                        attachment = bottomRight,
                        scope = scope,
                        decodeTarget = sideTarget,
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
                                decodeTarget = rememberFeedDecodeTarget(COLLAGE_MAX_WIDTH / row.size, COLLAGE_GRID_ROW_HEIGHT, cover = true),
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
private fun UncroppedImageStack(
    images: List<MessageAttachmentRef>,
    scope: RichContentScope?,
    decodedTiles: MutableMap<String, DecodedMedia>,
    onOpenIndex: (Int) -> Unit,
    modifier: Modifier,
) {
    val decodeTarget = rememberFittedDecodeTarget()
    val shape = RoundedCornerShape(UNCROPPED_RADIUS)
    val border = BorderStroke(GoatTokens.BorderWidth, GoatTheme.colors.border)
    Column(modifier = modifier, verticalArrangement = Arrangement.spacedBy(UNCROPPED_GAP)) {
        images.forEachIndexed { index, attachment ->
            MessageAttachmentImageTile(
                attachment = attachment,
                scope = scope,
                decodeTarget = decodeTarget,
                decodedTiles = decodedTiles,
                onPress = { onOpenIndex(index) },
                frame = { decoded ->
                    val size = resolveUncroppedImageSize(decoded)
                    Modifier
                        .widthIn(max = size.width.dp)
                        .fillMaxWidth()
                        .aspectRatio(size.width / size.height)
                        .clip(shape)
                        .border(border, shape)
                },
            )
        }
    }
}

@Composable
private fun MessageAttachmentImageTile(
    attachment: MessageAttachmentRef,
    scope: RichContentScope?,
    decodeTarget: MediaDecodeTarget,
    decodedTiles: MutableMap<String, DecodedMedia>,
    onPress: () -> Unit,
    modifier: Modifier = Modifier,
    frame: (DecodedMedia?) -> Modifier = { Modifier },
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
        cacheKey?.let { lookupUnifiedDecodedMedia(it, decodeTarget) }?.also { hit ->
            decodedTiles[attachment.attachmentId] = hit
        }
    }
    var loading by remember(attachment.attachmentId, scope?.environmentId, cacheKey) {
        mutableStateOf(scope != null && cachedOnMount == null)
    }
    val decoded = decodedTiles[attachment.attachmentId] ?: cachedOnMount

    val reloads = rememberConnectionReloads(scope, cacheKey, isLoaded = decoded != null && decoded !is DecodedMedia.Failed)

    LaunchedEffect(attachment.attachmentId, scope?.environmentId, scope?.threadId, cacheKey, decodeTarget, retryRevision, reloads.count) {
        if (scope == null || cacheKey == null) {
            loading = false
            return@LaunchedEffect
        }
        if (retryRevision == 0) {
            val hit = lookupUnifiedDecodedMedia(cacheKey, decodeTarget)
            if (hit != null) {
                decodedTiles[attachment.attachmentId] = hit
                loading = false
                return@LaunchedEffect
            }
        }
        loading = true
        val directHost = scope.host as? DirectDiskRichMediaHost
        val loaded = reloads.track { loadAndDecodeCachedMedia(
            cacheKey = cacheKey,
            fallbackName = attachment.name,
            fallbackMimeType = attachment.mimeType.ifBlank { "image/png" },
            dispatcher = decodeDispatcher,
            bypassCache = retryRevision > 0,
            target = decodeTarget,
            directDiskFetch = directHost?.takeIf { attachment.localUri == null }?.let { host ->
                { sink ->
                    host.fetchThreadAttachmentToFile(
                        scope.environmentId,
                        scope.threadId,
                        attachment.attachmentId,
                        sink,
                    )
                }
            },
            load = { scope.loadAttachment(context, attachment) },
        ) }
        decodedTiles[attachment.attachmentId] = loaded
        loading = false
    }

    Box(
        modifier = modifier
            .then(frame(decoded))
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
                DecodedRasterImage(
                    raster = raster,
                    contentDescription = stringResource(R.string.action_open_named, attachment.name),
                    contentScale = if (decodeTarget.cover) ContentScale.Crop else ContentScale.Fit,
                    modifier = Modifier
                        .fillMaxSize()
                        .clickable(role = Role.Image, onClick = onPress),
                    target = decodeTarget,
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

/** The box a feed image of [width] x [height] is decoded for. */
@Composable
internal fun rememberFeedDecodeTarget(width: Dp, height: Dp, cover: Boolean): MediaDecodeTarget {
    val density = LocalDensity.current
    return remember(density, width, height, cover) {
        with(density) {
            MediaDecodeTarget(width.roundToPx().coerceAtMost(MAX_FEED_DECODE_WIDTH_PX), height.roundToPx(), cover)
        }
    }
}

/** The 480dp box Markdown images and tool screenshots are fitted into (RN `markdownImageSize.ts`). */
@Composable
internal fun rememberFittedDecodeTarget(): MediaDecodeTarget =
    rememberFeedDecodeTarget(MARKDOWN_IMAGE_MAX_WIDTH.dp, MARKDOWN_IMAGE_MAX_HEIGHT.dp, cover = false)

/**
 * Draws [raster], and plays it when its file is a GIF or an animated WebP. The first frame stays on Android 8 and older,
 * and in the feed while the system setting "Remove animations" is on. The viewer sets [playWhenMotionIsReduced] because
 * the person opened that image on purpose.
 */
@Composable
internal fun DecodedRasterImage(
    raster: DecodedMedia.Raster,
    contentDescription: String?,
    contentScale: ContentScale,
    modifier: Modifier = Modifier,
    target: MediaDecodeTarget? = null,
    playWhenMotionIsReduced: Boolean = false,
) {
    val file = raster.diskFile.takeIf { raster.animated }
    val painter = if (file != null) rememberAnimationPainter(file, target, playWhenMotionIsReduced) else null
    if (painter != null) {
        Image(painter = painter, contentDescription = contentDescription, contentScale = contentScale, modifier = modifier)
    } else {
        Image(
            bitmap = raster.imageBitmap,
            contentDescription = contentDescription,
            contentScale = contentScale,
            modifier = modifier,
        )
    }
}

@Composable
private fun rememberAnimationPainter(file: File, target: MediaDecodeTarget?, playWhenMotionIsReduced: Boolean): Painter? {
    val dispatcher = LocalMediaDecodeDispatcher.current
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    val play = playWhenMotionIsReduced || !rememberSystemReduceMotionEnabled()
    val painter by produceState<AnimatedDrawablePainter?>(null, file, target, play) {
        value = if (play) {
            withContext(dispatcher) { decodeAnimatedDrawable(file, target) }?.let(::AnimatedDrawablePainter)
        } else {
            null
        }
    }
    DisposableEffect(painter, lifecycle) {
        val current = painter
        val observer = LifecycleEventObserver { _, event ->
            when (event) {
                Lifecycle.Event.ON_START -> current?.start()
                Lifecycle.Event.ON_STOP -> current?.stop()
                else -> Unit
            }
        }
        lifecycle.addObserver(observer)
        onDispose {
            lifecycle.removeObserver(observer)
            current?.stop()
        }
    }
    return painter
}

/** Redraws whenever [drawable] asks for its next frame. */
private class AnimatedDrawablePainter(private val drawable: Drawable) : Painter(), Drawable.Callback {
    private val handler = Handler(Looper.getMainLooper())
    private var frame by mutableIntStateOf(0)

    override val intrinsicSize = Size(drawable.intrinsicWidth.toFloat(), drawable.intrinsicHeight.toFloat())

    override fun DrawScope.onDraw() {
        frame // Reading it here makes the next frame redraw without recomposing.
        drawable.setBounds(0, 0, size.width.roundToInt(), size.height.roundToInt())
        drawIntoCanvas { drawable.draw(it.nativeCanvas) }
    }

    fun start() {
        drawable.callback = this
        (drawable as Animatable).start()
    }

    fun stop() {
        (drawable as Animatable).stop()
        drawable.callback = null
        handler.removeCallbacksAndMessages(null)
    }

    override fun invalidateDrawable(who: Drawable) {
        frame++
    }

    override fun scheduleDrawable(who: Drawable, what: Runnable, `when`: Long) {
        handler.postAtTime(what, `when`)
    }

    override fun unscheduleDrawable(who: Drawable, what: Runnable) = handler.removeCallbacks(what)
}
