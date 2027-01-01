package si.goat.mobile.features.media.viewer

import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.media.ExifInterface
import android.net.Uri
import androidx.activity.compose.BackHandler
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.calculatePan
import androidx.compose.foundation.gestures.calculateZoom
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.pager.HorizontalPager
import androidx.compose.foundation.pager.rememberPagerState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.BrokenImage
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.MutableState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.input.pointer.positionChanged
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import java.io.File
import java.io.InputStream
import kotlin.math.abs
import kotlin.math.roundToInt
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import si.goat.mobile.R
import si.goat.mobile.designsystem.l10n.describedAs
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.media.studio.applyMediaExifOrientation

/** Fullscreen matte obsidian (`#0B0B0D`) image lightbox with pinch zoom, double-tap, drag-to-dismiss, and pager. */
@Composable
fun ImageLightboxView(
    images: List<LightboxImageItem>,
    initialIndex: Int = 0,
    onDismiss: () -> Unit,
    modifier: Modifier = Modifier,
    onShare: ((LightboxImageItem) -> Unit)? = null,
    imageContent: (@Composable (LightboxImageItem) -> Unit)? = null,
    headerActions: (@Composable (LightboxImageItem) -> Unit)? = null,
    headerCaption: ((LightboxImageItem) -> String?)? = null,
) {
    val context = LocalContext.current
    val density = LocalDensity.current
    val dismissThresholdPx = remember(density) { with(density) { 120.dp.toPx() } }
    val clampedInitial = LightboxMath.clampPageIndex(initialIndex, images.size)
    val entryIds = remember(images) { lightboxEntryIds(images) }

    val stateHolder = remember { mutableStateOf(ImageLightboxState.initial(images, clampedInitial)) }
    val state = stateHolder.value
    var shareErrorMessage by remember { mutableStateOf<String?>(null) }
    val currentOnDismiss by rememberUpdatedState(onDismiss)

    BackHandler(enabled = true) { currentOnDismiss() }

    val pagerState = rememberPagerState(initialPage = clampedInitial, pageCount = { images.size.coerceAtLeast(1) })

    LaunchedEffect(images) {
        val current = stateHolder.value
        val sameIds = current.images.size == images.size && current.images.indices.all { current.images[it].id == images[it].id }
        if (sameIds && current.images != images) stateHolder.value = current.copy(images = images)
    }

    var lastResetKey by remember { mutableStateOf(entryIds to clampedInitial) }
    LaunchedEffect(entryIds, clampedInitial) {
        val nextKey = entryIds to clampedInitial
        if (nextKey != lastResetKey) {
            lastResetKey = nextKey
            stateHolder.value = ImageLightboxState.initial(images, clampedInitial)
            if (images.isNotEmpty() && pagerState.currentPage != clampedInitial) pagerState.scrollToPage(clampedInitial)
        }
    }

    val displayedIndex = LightboxMath.clampPageIndex(pagerState.currentPage, images.size)
    val displayedItem = images.getOrNull(displayedIndex)

    LaunchedEffect(displayedIndex, entryIds) {
        if (images.isNotEmpty() && stateHolder.value.currentIndex != displayedIndex) {
            stateHolder.value = stateHolder.value.selectPage(displayedIndex)
        }
    }

    val animatedScrimAlpha by animateFloatAsState(
        targetValue = LightboxMath.dismissScrimAlpha(state.verticalDragOffsetY, dismissThresholdPx, state.scale),
        animationSpec = tween(durationMillis = 90),
        label = "lightbox-scrim-alpha",
    )

    val obsidianScrim = GoatTokens.DarkScreen.copy(alpha = animatedScrimAlpha)
    val chromeInk = GoatTokens.DarkPrimaryInk
    val chromeSurface = GoatTokens.DarkCard.copy(alpha = 0.92f)
    val chromeBorder = GoatTokens.DarkBorder

    Box(
        modifier = modifier
            .fillMaxSize()
            .background(obsidianScrim)
            .describedAs(
                if (images.size > 1) stringResource(R.string.label_image_viewer_of, displayedIndex + 1, images.size)
                else stringResource(R.string.label_image_viewer),
            ),
    ) {
        if (images.isEmpty()) {
            LightboxEmptyState(ink = chromeInk, modifier = Modifier.align(Alignment.Center))
        } else {
            HorizontalPager(
                state = pagerState,
                userScrollEnabled = !state.isZoomed,
                modifier = Modifier.fillMaxSize(),
            ) { page ->
                LightboxZoomablePage(
                    item = images[page],
                    pageIndex = page,
                    totalCount = images.size,
                    isCurrentPage = page == displayedIndex,
                    stateHolder = stateHolder,
                    dismissThresholdPx = dismissThresholdPx,
                    onDismiss = { currentOnDismiss() },
                    imageContent = imageContent,
                )
            }
        }

        AnimatedVisibility(
            visible = state.chromeVisible,
            enter = fadeIn(tween(durationMillis = 120)),
            exit = fadeOut(tween(durationMillis = 100)),
            modifier = Modifier.align(Alignment.TopCenter),
        ) {
            LightboxTopChrome(
                title = displayedItem?.title,
                caption = displayedItem?.let { headerCaption?.invoke(it) },
                currentIndex = displayedIndex,
                totalCount = images.size,
                scale = state.scale,
                ink = chromeInk,
                canShare = canShareLightboxItem(displayedItem, hasCustomShareHandler = onShare != null),
                onClose = onDismiss,
                onShare = {
                    val active = displayedItem ?: return@LightboxTopChrome
                    shareErrorMessage = null
                    if (onShare != null) onShare(active)
                    else if (!shareLightboxItemFallback(context, active)) {
                        shareErrorMessage = "Unable to open share sheet for this image."
                    }
                },
                trailingActions = if (headerActions != null && displayedItem != null) {
                    { headerActions(displayedItem) }
                } else null,
            )
        }

        if (images.size > 1 && state.chromeVisible) {
            LightboxPagerIndicator(
                currentIndex = displayedIndex,
                totalCount = images.size,
                ink = chromeInk,
                container = chromeSurface,
                border = chromeBorder,
                modifier = Modifier
                    .align(Alignment.BottomCenter)
                    .windowInsetsPadding(WindowInsets.navigationBars)
                    .padding(bottom = 20.dp),
            )
        }

        shareErrorMessage?.let { message ->
            Surface(
                onClick = { shareErrorMessage = null },
                shape = RoundedCornerShape(14.dp),
                color = GoatTokens.DarkColors.dangerSurface,
                border = BorderStroke(GoatTokens.BorderWidth, GoatTokens.DarkColors.dangerBorder),
                modifier = Modifier
                    .align(Alignment.BottomCenter)
                    .windowInsetsPadding(WindowInsets.navigationBars)
                    .padding(horizontal = 20.dp, vertical = if (images.size > 1) 64.dp else 20.dp)
                    .heightIn(min = GoatTokens.MinTouchTarget),
            ) {
                Row(
                    modifier = Modifier.padding(horizontal = 14.dp, vertical = 10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Text(text = message, style = MaterialTheme.typography.bodySmall, color = GoatTokens.DarkColors.danger)
                }
            }
        }
    }
}

@Composable
private fun LightboxPagerIndicator(
    currentIndex: Int,
    totalCount: Int,
    ink: Color,
    container: Color,
    border: Color,
    modifier: Modifier = Modifier,
) {
    Surface(
        shape = RoundedCornerShape(16.dp),
        color = container,
        border = BorderStroke(GoatTokens.BorderWidth, border),
        modifier = modifier.describedAs(stringResource(R.string.label_image_of, currentIndex + 1, totalCount)),
    ) {
        if (totalCount <= 7) {
            Row(
                modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp),
                horizontalArrangement = Arrangement.spacedBy(6.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                repeat(totalCount) { idx ->
                    val active = idx == currentIndex
                    Box(
                        modifier = Modifier
                            .size(if (active) 7.dp else 6.dp)
                            .background(if (active) ink else GoatTokens.DarkTertiaryInk, CircleShape),
                    )
                }
            }
        } else {
            Text(
                text = "${currentIndex + 1} / $totalCount",
                style = GoatTokens.TabularNumericStyle,
                color = ink,
                modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp),
            )
        }
    }
}

@Composable
private fun LightboxZoomablePage(
    item: LightboxImageItem,
    pageIndex: Int,
    totalCount: Int,
    isCurrentPage: Boolean,
    stateHolder: MutableState<ImageLightboxState>,
    dismissThresholdPx: Float,
    onDismiss: () -> Unit,
    imageContent: (@Composable (LightboxImageItem) -> Unit)?,
) {
    val state = stateHolder.value
    val scale = if (isCurrentPage) state.scale else LightboxMath.MIN_ZOOM
    val offsetX = if (isCurrentPage) state.offsetX else 0f
    val offsetY = if (isCurrentPage) state.offsetY else 0f
    val verticalDragOffsetY = if (isCurrentPage) state.verticalDragOffsetY else 0f

    var viewportSize by remember { mutableStateOf(IntSize.Zero) }
    var imageIntrinsicSize by remember(item.id, item.source) {
        val initial = (item.source as? LightboxImageSource.BitmapSource)?.bitmap?.let { IntSize(it.width, it.height) } ?: IntSize.Zero
        mutableStateOf(initial)
    }
    val currentOnDismiss by rememberUpdatedState(onDismiss)

    val accessibilityLabel = item.contentDescription ?: item.title?.let { stringResource(R.string.label_image_named, it) } ?: stringResource(R.string.label_image_of, pageIndex + 1, totalCount)
    val zoomStateLabel = if (LightboxMath.isZoomed(scale)) stringResource(R.string.label_zoomed, (scale * 100).roundToInt()) else stringResource(R.string.label_zoom_default)
    val controlsActionLabel = stringResource(if (state.chromeVisible) R.string.label_hide_controls else R.string.label_show_controls)
    val zoomActionLabel = stringResource(if (LightboxMath.isZoomed(scale)) R.string.label_zoom_reset else R.string.label_zoom_in)

    Box(
        contentAlignment = Alignment.Center,
        modifier = Modifier
            .fillMaxSize()
            .onSizeChanged { viewportSize = it }
            .semantics {
                contentDescription = accessibilityLabel
                stateDescription = zoomStateLabel
                customActions = listOf(
                    CustomAccessibilityAction(zoomActionLabel) {
                        stateHolder.value = stateHolder.value.toggleDoubleTap()
                        true
                    },
                    CustomAccessibilityAction(controlsActionLabel) {
                        stateHolder.value = stateHolder.value.toggleChrome()
                        true
                    },
                )
            }
            .pointerInput(item.id, dismissThresholdPx) {
                detectTapGestures(
                    onTap = { stateHolder.value = stateHolder.value.toggleChrome() },
                    onDoubleTap = { stateHolder.value = stateHolder.value.toggleDoubleTap() },
                )
            }
            .pointerInput(item.id, dismissThresholdPx) {
                awaitEachGesture {
                    awaitFirstDown(requireUnconsumed = false)
                    var verticalDragActive = false
                    var lockedHorizontalForPager = false
                    val touchSlop = viewConfiguration.touchSlop
                    var accumX = 0f
                    var accumY = 0f

                    do {
                        val event = awaitPointerEvent()
                        val pressedCount = event.changes.count { it.pressed }
                        if (pressedCount == 0) break
                        val zoomChange = event.calculateZoom()
                        val panChange = event.calculatePan()
                        val liveState = stateHolder.value

                        if (pressedCount >= 2 || liveState.isZoomed) {
                            verticalDragActive = false
                            if (zoomChange != 1f || panChange.x != 0f || panChange.y != 0f) {
                                stateHolder.value = liveState.applyPinchZoom(
                                    zoomChange, panChange.x, panChange.y,
                                    viewportSize.width.toFloat(), viewportSize.height.toFloat(),
                                    imageIntrinsicSize.width.toFloat(), imageIntrinsicSize.height.toFloat(),
                                )
                                event.changes.forEach { if (it.positionChanged()) it.consume() }
                            }
                        } else if (!lockedHorizontalForPager) {
                            accumX += panChange.x
                            accumY += panChange.y
                            if (!verticalDragActive) {
                                val absX = abs(accumX)
                                val absY = abs(accumY)
                                if (absY > touchSlop && absY > absX * 1.25f) {
                                    verticalDragActive = true
                                    stateHolder.value = stateHolder.value.updateVerticalDrag(accumY)
                                    event.changes.forEach { if (it.positionChanged()) it.consume() }
                                } else if (absX > touchSlop && absX >= absY) {
                                    lockedHorizontalForPager = true
                                }
                            } else if (panChange.y != 0f) {
                                stateHolder.value = stateHolder.value.updateVerticalDrag(panChange.y)
                                event.changes.forEach { if (it.positionChanged()) it.consume() }
                            }
                        }
                    } while (event.changes.any { it.pressed })

                    if (verticalDragActive) {
                        val (nextState, shouldDismiss) = stateHolder.value.releaseVerticalDrag(dismissThresholdPx)
                        stateHolder.value = nextState
                        if (shouldDismiss) currentOnDismiss()
                    }
                }
            },
    ) {
        Box(
            contentAlignment = Alignment.Center,
            modifier = Modifier
                .fillMaxSize()
                .graphicsLayer {
                    scaleX = scale
                    scaleY = scale
                    translationX = offsetX
                    translationY = offsetY + verticalDragOffsetY
                },
        ) {
            if (imageContent != null) {
                imageContent(item)
            } else {
                LightboxDecodedImage(item = item, onBitmapSizeResolved = { w, h -> imageIntrinsicSize = IntSize(w, h) })
            }
        }
    }
}

@Composable
private fun LightboxDecodedImage(item: LightboxImageItem, onBitmapSizeResolved: (Int, Int) -> Unit) {
    val context = LocalContext.current
    var decodedBitmap by remember(item.id, item.source) {
        mutableStateOf((item.source as? LightboxImageSource.BitmapSource)?.bitmap)
    }
    var failed by remember(item.id, item.source) { mutableStateOf(false) }

    LaunchedEffect(item.id, item.source) {
        when (val src = item.source) {
            is LightboxImageSource.BitmapSource -> {
                decodedBitmap = src.bitmap
                onBitmapSizeResolved(src.bitmap.width, src.bitmap.height)
                failed = false
            }
            is LightboxImageSource.LocalFilePath -> {
                failed = false
                val loaded = decodeBoundedBitmapOffMain(openStream = { File(src.path).takeIf { it.isFile }?.inputStream() })
                decodedBitmap = loaded
                loaded?.let { onBitmapSizeResolved(it.width, it.height) }
                failed = loaded == null
            }
            is LightboxImageSource.ContentUri -> {
                failed = false
                val uri = runCatching { Uri.parse(src.uriString) }.getOrNull()
                val loaded = uri?.let {
                    decodeBoundedBitmapOffMain(openStream = { runCatching { context.contentResolver.openInputStream(it) }.getOrNull() })
                }
                decodedBitmap = loaded
                loaded?.let { onBitmapSizeResolved(it.width, it.height) }
                failed = loaded == null
            }
        }
    }

    when {
        decodedBitmap != null -> Image(
            bitmap = decodedBitmap!!,
            contentDescription = null,
            contentScale = ContentScale.Fit,
            modifier = Modifier.fillMaxSize(),
        )
        failed -> Column(
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(8.dp),
            modifier = Modifier.padding(24.dp),
        ) {
            Icon(Icons.Outlined.BrokenImage, null, tint = GoatTokens.DarkColors.foregroundMuted, modifier = Modifier.size(32.dp))
            Text(stringResource(R.string.label_image_failed), style = MaterialTheme.typography.bodyMedium, color = GoatTokens.DarkColors.foregroundMuted)
        }
        else -> CircularProgressIndicator(color = GoatTokens.DarkPrimaryInk, strokeWidth = 2.dp, modifier = Modifier.size(28.dp))
    }
}

@Composable
private fun LightboxEmptyState(ink: Color, modifier: Modifier = Modifier) {
    Column(
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(8.dp),
        modifier = modifier.padding(24.dp),
    ) {
        Icon(Icons.Outlined.BrokenImage, null, tint = GoatTokens.DarkColors.foregroundMuted, modifier = Modifier.size(32.dp))
        Text(stringResource(R.string.label_no_image), style = MaterialTheme.typography.bodyMedium, color = ink)
    }
}

/** Two-pass off-main-thread bitmap decoder with bounded `inSampleSize` and EXIF orientation fix. */
internal suspend fun decodeBoundedBitmapOffMain(
    openStream: () -> InputStream?,
    maxDimensionPx: Int = LightboxMath.DEFAULT_DECODE_MAX_DIMENSION_PX,
    dispatcher: CoroutineDispatcher = Dispatchers.IO,
): ImageBitmap? = withContext(dispatcher) {
    runCatching {
        val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        val boundsStream = openStream() ?: return@withContext null
        boundsStream.use { BitmapFactory.decodeStream(it, null, bounds) }
        val srcW = bounds.outWidth
        val srcH = bounds.outHeight
        if (srcW <= 0 || srcH <= 0) return@withContext null
        val orientation = openStream()?.use { exifStream ->
            runCatching { ExifInterface(exifStream).getAttributeInt(ExifInterface.TAG_ORIENTATION, ExifInterface.ORIENTATION_NORMAL) }
                .getOrDefault(ExifInterface.ORIENTATION_NORMAL)
        } ?: ExifInterface.ORIENTATION_NORMAL
        var sampleSize = 1
        while ((srcW / sampleSize) > maxDimensionPx || (srcH / sampleSize) > maxDimensionPx) sampleSize *= 2
        val decodeStream = openStream() ?: return@withContext null
        val decoded = decodeStream.use { BitmapFactory.decodeStream(it, null, BitmapFactory.Options().apply { inSampleSize = sampleSize }) }
            ?: return@withContext null
        applyExifOrientation(decoded, orientation).asImageBitmap()
    }.getOrNull()
}

internal fun applyExifOrientation(bitmap: Bitmap, orientation: Int): Bitmap =
    applyMediaExifOrientation(bitmap, orientation)

private fun shareLightboxItemFallback(context: Context, item: LightboxImageItem): Boolean {
    if (!canShareLightboxItem(item, hasCustomShareHandler = false)) return false
    val contentUri = (item.source as? LightboxImageSource.ContentUri)?.let { runCatching { Uri.parse(it.uriString) }.getOrNull() }
        ?: return false
    val sendIntent = Intent(Intent.ACTION_SEND).apply {
        type = item.mimeType.ifBlank { "image/*" }
        putExtra(Intent.EXTRA_STREAM, contentUri)
        addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
    }
    return runCatching {
        context.startActivity(Intent.createChooser(sendIntent, item.title ?: "Share image").apply { addFlags(Intent.FLAG_ACTIVITY_NEW_TASK) })
        true
    }.getOrDefault(false)
}
