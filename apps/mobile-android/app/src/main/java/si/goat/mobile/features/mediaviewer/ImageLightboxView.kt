package si.goat.mobile.features.mediaviewer

import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Matrix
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
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.pager.HorizontalPager
import androidx.compose.foundation.pager.rememberPagerState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.BrokenImage
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.Share
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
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
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import si.goat.mobile.ui.theme.GoatTokens
import java.io.File
import java.io.InputStream
import kotlin.math.abs
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt

/**
 * Pure zoom, pan, drag-to-dismiss, and multi-image pager math for [ImageLightboxView].
 *
 * Keeps all gesture bounds deterministic and JVM-unit-testable without requiring an emulator.
 */
object LightboxMath {
    const val MIN_ZOOM: Float = 1f
    const val MAX_ZOOM: Float = 4f
    const val DOUBLE_TAP_ZOOM: Float = 2.5f
    const val ZOOM_EPSILON: Float = 0.01f
    const val DEFAULT_DISMISS_THRESHOLD_PX: Float = 160f
    const val MIN_SCRIM_ALPHA: Float = 0.35f
    const val DEFAULT_DECODE_MAX_DIMENSION_PX: Int = 2048

    fun clampZoom(scale: Float): Float {
        if (!scale.isFinite()) return MIN_ZOOM
        return scale.coerceIn(MIN_ZOOM, MAX_ZOOM)
    }

    fun isZoomed(scale: Float): Boolean =
        scale.isFinite() && scale > MIN_ZOOM + ZOOM_EPSILON

    fun toggleDoubleTapZoom(currentScale: Float): Float =
        if (isZoomed(currentScale)) MIN_ZOOM else DOUBLE_TAP_ZOOM

    /**
     * Clamps pan offsets against the zoomed rendered image bounds inside the viewport.
     * When [imageWidth]/[imageHeight] are omitted (<= 0), falls back to the viewport dimensions.
     */
    fun clampPanOffset(
        offsetX: Float,
        offsetY: Float,
        scale: Float,
        viewportWidth: Float,
        viewportHeight: Float,
        imageWidth: Float = 0f,
        imageHeight: Float = 0f,
    ): Pair<Float, Float> {
        val safeScale = clampZoom(scale)
        if (!isZoomed(safeScale) || viewportWidth <= 0f || viewportHeight <= 0f) {
            return 0f to 0f
        }
        val safeX = if (offsetX.isFinite()) offsetX else 0f
        val safeY = if (offsetY.isFinite()) offsetY else 0f

        val (fittedW, fittedH) = if (imageWidth > 0f && imageHeight > 0f) {
            val fitScale = min(viewportWidth / imageWidth, viewportHeight / imageHeight)
            (imageWidth * fitScale) to (imageHeight * fitScale)
        } else {
            viewportWidth to viewportHeight
        }

        val maxOffsetX = max(0f, ((fittedW * safeScale) - viewportWidth) / 2f)
        val maxOffsetY = max(0f, ((fittedH * safeScale) - viewportHeight) / 2f)
        return safeX.coerceIn(-maxOffsetX, maxOffsetX) to safeY.coerceIn(-maxOffsetY, maxOffsetY)
    }

    fun shouldDismissOnVerticalDrag(
        dragOffsetY: Float,
        thresholdPx: Float = DEFAULT_DISMISS_THRESHOLD_PX,
        scale: Float = MIN_ZOOM,
    ): Boolean {
        if (isZoomed(scale)) return false
        if (!dragOffsetY.isFinite() || !thresholdPx.isFinite() || thresholdPx <= 0f) return false
        return abs(dragOffsetY) >= thresholdPx
    }

    fun dismissScrimAlpha(
        dragOffsetY: Float,
        thresholdPx: Float = DEFAULT_DISMISS_THRESHOLD_PX,
        scale: Float = MIN_ZOOM,
    ): Float {
        if (isZoomed(scale) || !dragOffsetY.isFinite() || !thresholdPx.isFinite() || thresholdPx <= 0f) {
            return 1f
        }
        val progress = (abs(dragOffsetY) / (thresholdPx * 1.5f)).coerceIn(0f, 1f)
        return (1f - progress * (1f - MIN_SCRIM_ALPHA)).coerceIn(MIN_SCRIM_ALPHA, 1f)
    }

    fun clampPageIndex(index: Int, count: Int): Int {
        if (count <= 0) return 0
        return index.coerceIn(0, count - 1)
    }
}

/** Source backing a single image displayed inside [ImageLightboxView]. */
sealed interface LightboxImageSource {
    data class BitmapSource(val bitmap: ImageBitmap) : LightboxImageSource
    data class LocalFilePath(val path: String) : LightboxImageSource
    data class ContentUri(val uriString: String) : LightboxImageSource
}

/** One image entry rendered in [ImageLightboxView]. */
data class LightboxImageItem(
    val id: String,
    val title: String? = null,
    val contentDescription: String? = null,
    val mimeType: String = "image/*",
    val source: LightboxImageSource,
)

/** Immutable state snapshot for [ImageLightboxView]. */
data class ImageLightboxState(
    val images: List<LightboxImageItem>,
    val currentIndex: Int = 0,
    val scale: Float = LightboxMath.MIN_ZOOM,
    val offsetX: Float = 0f,
    val offsetY: Float = 0f,
    val verticalDragOffsetY: Float = 0f,
    val chromeVisible: Boolean = true,
) {
    val isZoomed: Boolean
        get() = LightboxMath.isZoomed(scale)

    val currentItem: LightboxImageItem?
        get() = images.getOrNull(LightboxMath.clampPageIndex(currentIndex, images.size))

    fun applyPinchZoom(
        zoomFactor: Float,
        panDeltaX: Float,
        panDeltaY: Float,
        viewportWidth: Float,
        viewportHeight: Float,
        imageWidth: Float = 0f,
        imageHeight: Float = 0f,
    ): ImageLightboxState {
        val safeZoom = if (zoomFactor.isFinite() && zoomFactor > 0f) zoomFactor else 1f
        val nextScale = LightboxMath.clampZoom(scale * safeZoom)
        val rawX = offsetX + (if (panDeltaX.isFinite()) panDeltaX else 0f)
        val rawY = offsetY + (if (panDeltaY.isFinite()) panDeltaY else 0f)
        val (clampedX, clampedY) = LightboxMath.clampPanOffset(
            offsetX = rawX,
            offsetY = rawY,
            scale = nextScale,
            viewportWidth = viewportWidth,
            viewportHeight = viewportHeight,
            imageWidth = imageWidth,
            imageHeight = imageHeight,
        )
        return copy(
            scale = nextScale,
            offsetX = clampedX,
            offsetY = clampedY,
            verticalDragOffsetY = 0f,
        )
    }

    fun toggleDoubleTap(): ImageLightboxState {
        val nextScale = LightboxMath.toggleDoubleTapZoom(scale)
        return copy(
            scale = nextScale,
            offsetX = 0f,
            offsetY = 0f,
            verticalDragOffsetY = 0f,
        )
    }

    fun updateVerticalDrag(deltaY: Float): ImageLightboxState {
        if (isZoomed || !deltaY.isFinite()) return copy(verticalDragOffsetY = 0f)
        return copy(verticalDragOffsetY = verticalDragOffsetY + deltaY)
    }

    fun releaseVerticalDrag(
        thresholdPx: Float = LightboxMath.DEFAULT_DISMISS_THRESHOLD_PX,
    ): Pair<ImageLightboxState, Boolean> {
        val shouldDismiss = LightboxMath.shouldDismissOnVerticalDrag(
            dragOffsetY = verticalDragOffsetY,
            thresholdPx = thresholdPx,
            scale = scale,
        )
        return copy(verticalDragOffsetY = 0f) to shouldDismiss
    }

    fun selectPage(index: Int): ImageLightboxState {
        val clamped = LightboxMath.clampPageIndex(index, images.size)
        return copy(
            currentIndex = clamped,
            scale = LightboxMath.MIN_ZOOM,
            offsetX = 0f,
            offsetY = 0f,
            verticalDragOffsetY = 0f,
        )
    }

    fun toggleChrome(): ImageLightboxState = copy(chromeVisible = !chromeVisible)

    companion object {
        fun initial(
            images: List<LightboxImageItem>,
            startIndex: Int = 0,
        ): ImageLightboxState = ImageLightboxState(
            images = images,
            currentIndex = LightboxMath.clampPageIndex(startIndex, images.size),
        )
    }
}

/**
 * Returns true when the Share button can execute a real share action (never a silent no-op).
 * Without a custom [onShare] handler, Android API 24+ only allows direct sharing of `content://` URIs.
 */
internal fun canShareLightboxItem(
    item: LightboxImageItem?,
    hasCustomShareHandler: Boolean,
): Boolean {
    if (item == null) return false
    if (hasCustomShareHandler) return true
    val contentUri = item.source as? LightboxImageSource.ContentUri ?: return false
    val parsed = runCatching { Uri.parse(contentUri.uriString) }.getOrNull() ?: return false
    return parsed.scheme.equals("content", ignoreCase = true) && !parsed.authority.isNullOrBlank()
}

/**
 * Fullscreen matte obsidian (`#0B0B0D`, Recessed Precision — never pure `#000000`) image lightbox.
 *
 * Parity mirror of iOS Wave 8E ImageLightboxView:
 * - Pinch-to-zoom (`1f..4f`) with bounded panning against fitted image bounds while zoomed.
 * - Double-tap zoom toggle (`1f` <-> `2.5f`).
 * - Vertical drag-to-dismiss with threshold and dynamic scrim opacity attenuation (only at `1f`).
 * - Multi-image `HorizontalPager` with quiet tabular `1 / N` indicator (silent for single image, PHIL-02).
 * - Single-bar top chrome with Close + Share (`>= 48dp` targets, TalkBack labels, `BackHandler`).
 */
@Composable
fun ImageLightboxView(
    images: List<LightboxImageItem>,
    initialIndex: Int = 0,
    onDismiss: () -> Unit,
    modifier: Modifier = Modifier,
    onShare: ((LightboxImageItem) -> Unit)? = null,
    imageContent: (@Composable (LightboxImageItem) -> Unit)? = null,
) {
    val context = LocalContext.current
    val density = LocalDensity.current
    val dismissThresholdPx = remember(density) { with(density) { 120.dp.toPx() } }
    val clampedInitial = LightboxMath.clampPageIndex(initialIndex, images.size)

    // Use a stable MutableState holder so pointerInput loops always read live state within a frame.
    val stateHolder = remember { mutableStateOf(ImageLightboxState.initial(images, clampedInitial)) }
    val state = stateHolder.value
    var shareErrorMessage by remember { mutableStateOf<String?>(null) }
    val currentOnDismiss by rememberUpdatedState(onDismiss)

    BackHandler(enabled = true) {
        currentOnDismiss()
    }

    val safePageCount = images.size.coerceAtLeast(1)
    val pagerState = rememberPagerState(
        initialPage = clampedInitial,
        pageCount = { safePageCount },
    )

    // Synchronize pager + gesture state whenever the caller updates `images` or `initialIndex`.
    LaunchedEffect(images, clampedInitial) {
        stateHolder.value = ImageLightboxState.initial(images, clampedInitial)
        if (images.isNotEmpty() && pagerState.currentPage != clampedInitial) {
            pagerState.scrollToPage(clampedInitial)
        }
    }

    // Derive displayed page canonically from the pager so top chrome and Share never drift.
    val displayedIndex = LightboxMath.clampPageIndex(pagerState.currentPage, images.size)
    val displayedItem = images.getOrNull(displayedIndex)

    LaunchedEffect(displayedIndex, images) {
        if (images.isNotEmpty() && stateHolder.value.currentIndex != displayedIndex) {
            stateHolder.value = stateHolder.value.selectPage(displayedIndex)
        }
    }

    val targetScrimAlpha = LightboxMath.dismissScrimAlpha(
        dragOffsetY = state.verticalDragOffsetY,
        thresholdPx = dismissThresholdPx,
        scale = state.scale,
    )
    val animatedScrimAlpha by animateFloatAsState(
        targetValue = targetScrimAlpha,
        animationSpec = tween(durationMillis = 90),
        label = "lightbox-scrim-alpha",
    )

    // Matte obsidian Recessed Precision backdrop (never pure #000000).
    val obsidianScrim = GoatTokens.DarkScreen.copy(alpha = animatedScrimAlpha)
    val chromeInk = GoatTokens.DarkPrimaryInk
    val chromeSurface = GoatTokens.DarkCard.copy(alpha = 0.92f)
    val chromeBorder = GoatTokens.DarkBorder

    Box(
        modifier = modifier
            .fillMaxSize()
            .background(obsidianScrim)
            .semantics {
                contentDescription = if (images.size > 1) {
                    "Image viewer, image ${displayedIndex + 1} of ${images.size}"
                } else {
                    "Image viewer"
                }
            },
    ) {
        if (images.isEmpty()) {
            LightboxEmptyState(
                ink = chromeInk,
                modifier = Modifier.align(Alignment.Center),
            )
        } else {
            HorizontalPager(
                state = pagerState,
                userScrollEnabled = !state.isZoomed,
                modifier = Modifier.fillMaxSize(),
            ) { page ->
                val item = images[page]
                val isCurrentPage = page == displayedIndex
                LightboxZoomablePage(
                    item = item,
                    pageIndex = page,
                    totalCount = images.size,
                    isCurrentPage = isCurrentPage,
                    stateHolder = stateHolder,
                    dismissThresholdPx = dismissThresholdPx,
                    onDismiss = { currentOnDismiss() },
                    imageContent = imageContent,
                )
            }
        }

        // Single-bar top chrome (Close + optional title / multi-image counter + Share when shareable).
        AnimatedVisibility(
            visible = state.chromeVisible,
            enter = fadeIn(tween(durationMillis = 120)),
            exit = fadeOut(tween(durationMillis = 100)),
            modifier = Modifier.align(Alignment.TopCenter),
        ) {
            val canShare = canShareLightboxItem(displayedItem, hasCustomShareHandler = onShare != null)
            LightboxTopChrome(
                title = displayedItem?.title,
                currentIndex = displayedIndex,
                totalCount = images.size,
                scale = state.scale,
                ink = chromeInk,
                canShare = canShare,
                onClose = onDismiss,
                onShare = {
                    val active = displayedItem ?: return@LightboxTopChrome
                    shareErrorMessage = null
                    if (onShare != null) {
                        onShare(active)
                    } else if (!shareLightboxItemFallback(context, active)) {
                        shareErrorMessage = "Unable to open share sheet for this image."
                    }
                },
            )
        }

        // Quiet multi-image pager dot strip at the bottom only when images.size > 1 (PHIL-02).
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
                    Text(
                        text = message,
                        style = MaterialTheme.typography.bodySmall,
                        color = GoatTokens.DarkColors.danger,
                    )
                }
            }
        }
    }
}

@Composable
private fun LightboxTopChrome(
    title: String?,
    currentIndex: Int,
    totalCount: Int,
    scale: Float,
    ink: Color,
    canShare: Boolean,
    onClose: () -> Unit,
    onShare: () -> Unit,
) {
    val mutedInk = GoatTokens.DarkColors.foregroundMuted
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .background(GoatTokens.DarkScreen.copy(alpha = 0.88f))
            .windowInsetsPadding(WindowInsets.statusBars)
            .heightIn(min = GoatTokens.HeaderRowHeight)
            .padding(horizontal = 8.dp, vertical = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        IconButton(
            onClick = onClose,
            modifier = Modifier.size(GoatTokens.MinTouchTarget),
        ) {
            Icon(
                imageVector = Icons.Outlined.Close,
                contentDescription = "Close image viewer",
                tint = ink,
                modifier = Modifier.size(22.dp),
            )
        }

        Column(
            modifier = Modifier
                .weight(1f)
                .padding(horizontal = 8.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            if (!title.isNullOrBlank()) {
                Text(
                    text = title,
                    style = MaterialTheme.typography.titleMedium,
                    color = ink,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.semantics { heading() },
                )
            }
            val sublabel = buildString {
                if (totalCount > 1) {
                    append("${currentIndex + 1} / $totalCount")
                }
                if (LightboxMath.isZoomed(scale)) {
                    if (isNotEmpty()) append(" · ")
                    append("${(scale * 10f).roundToInt() / 10f}x")
                }
            }
            if (sublabel.isNotEmpty()) {
                Text(
                    text = sublabel,
                    style = GoatTokens.TabularNumericStyle,
                    color = mutedInk,
                    maxLines = 1,
                )
            }
        }

        if (canShare) {
            IconButton(
                onClick = onShare,
                modifier = Modifier.size(GoatTokens.MinTouchTarget),
            ) {
                Icon(
                    imageVector = Icons.Outlined.Share,
                    contentDescription = "Share image",
                    tint = ink,
                    modifier = Modifier.size(20.dp),
                )
            }
        } else {
            Spacer(modifier = Modifier.width(GoatTokens.MinTouchTarget))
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
        modifier = modifier.semantics {
            contentDescription = "Image ${currentIndex + 1} of $totalCount"
        },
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
                            .background(
                                color = if (active) ink else GoatTokens.DarkTertiaryInk,
                                shape = CircleShape,
                            ),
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
        val initial = (item.source as? LightboxImageSource.BitmapSource)?.bitmap?.let {
            IntSize(it.width, it.height)
        } ?: IntSize.Zero
        mutableStateOf(initial)
    }
    val currentOnDismiss by rememberUpdatedState(onDismiss)

    val accessibilityLabel = item.contentDescription
        ?: item.title?.let { "Image: $it" }
        ?: "Image ${pageIndex + 1} of $totalCount"
    val zoomStateLabel = if (LightboxMath.isZoomed(scale)) {
        "Zoomed ${(scale * 100).roundToInt()} percent"
    } else {
        "Default zoom"
    }

    Box(
        contentAlignment = Alignment.Center,
        modifier = Modifier
            .fillMaxSize()
            .onSizeChanged { viewportSize = it }
            .semantics {
                contentDescription = accessibilityLabel
                stateDescription = zoomStateLabel
                customActions = listOf(
                    CustomAccessibilityAction(
                        label = if (LightboxMath.isZoomed(scale)) "Reset zoom" else "Zoom in",
                    ) {
                        stateHolder.value = stateHolder.value.toggleDoubleTap()
                        true
                    },
                    CustomAccessibilityAction(
                        label = if (state.chromeVisible) "Hide controls" else "Show controls",
                    ) {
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
                                    zoomFactor = zoomChange,
                                    panDeltaX = panChange.x,
                                    panDeltaY = panChange.y,
                                    viewportWidth = viewportSize.width.toFloat(),
                                    viewportHeight = viewportSize.height.toFloat(),
                                    imageWidth = imageIntrinsicSize.width.toFloat(),
                                    imageHeight = imageIntrinsicSize.height.toFloat(),
                                )
                                event.changes.forEach { change ->
                                    if (change.positionChanged()) change.consume()
                                }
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
                                    // Yield horizontal gestures to HorizontalPager.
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
                        if (shouldDismiss) {
                            currentOnDismiss()
                        }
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
                LightboxDecodedImage(
                    item = item,
                    onBitmapSizeResolved = { w, h -> imageIntrinsicSize = IntSize(w, h) },
                )
            }
        }
    }
}

@Composable
private fun LightboxDecodedImage(
    item: LightboxImageItem,
    onBitmapSizeResolved: (Int, Int) -> Unit,
) {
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
                val loaded = decodeBoundedBitmapOffMain(
                    openStream = { File(src.path).takeIf { it.isFile }?.inputStream() },
                )
                decodedBitmap = loaded
                if (loaded != null) {
                    onBitmapSizeResolved(loaded.width, loaded.height)
                }
                failed = loaded == null
            }

            is LightboxImageSource.ContentUri -> {
                failed = false
                val uri = runCatching { Uri.parse(src.uriString) }.getOrNull()
                val loaded = if (uri != null) {
                    decodeBoundedBitmapOffMain(
                        openStream = { runCatching { context.contentResolver.openInputStream(uri) }.getOrNull() },
                    )
                } else {
                    null
                }
                decodedBitmap = loaded
                if (loaded != null) {
                    onBitmapSizeResolved(loaded.width, loaded.height)
                }
                failed = loaded == null
            }
        }
    }

    when {
        decodedBitmap != null -> {
            Image(
                bitmap = decodedBitmap!!,
                contentDescription = null,
                contentScale = ContentScale.Fit,
                modifier = Modifier.fillMaxSize(),
            )
        }

        failed -> {
            Column(
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(8.dp),
                modifier = Modifier.padding(24.dp),
            ) {
                Icon(
                    imageVector = Icons.Outlined.BrokenImage,
                    contentDescription = null,
                    tint = GoatTokens.DarkColors.foregroundMuted,
                    modifier = Modifier.size(32.dp),
                )
                Text(
                    text = "Unable to load image",
                    style = MaterialTheme.typography.bodyMedium,
                    color = GoatTokens.DarkColors.foregroundMuted,
                )
            }
        }

        else -> {
            CircularProgressIndicator(
                color = GoatTokens.DarkPrimaryInk,
                strokeWidth = 2.dp,
                modifier = Modifier.size(28.dp),
            )
        }
    }
}

@Composable
private fun LightboxEmptyState(
    ink: Color,
    modifier: Modifier = Modifier,
) {
    Column(
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(8.dp),
        modifier = modifier.padding(24.dp),
    ) {
        Icon(
            imageVector = Icons.Outlined.BrokenImage,
            contentDescription = null,
            tint = GoatTokens.DarkColors.foregroundMuted,
            modifier = Modifier.size(32.dp),
        )
        Text(
            text = "No image to display",
            style = MaterialTheme.typography.bodyMedium,
            color = ink,
        )
    }
}

/**
 * Two-pass off-main-thread bitmap decoder with bounded `inSampleSize` and EXIF orientation fix.
 *
 * Note: `BitmapFactory.decodeStream` with `inJustDecodeBounds = true` returns `null` on success,
 * so bounds validity is checked via `bounds.outWidth` / `bounds.outHeight`.
 */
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
            runCatching {
                ExifInterface(exifStream).getAttributeInt(
                    ExifInterface.TAG_ORIENTATION,
                    ExifInterface.ORIENTATION_NORMAL,
                )
            }.getOrDefault(ExifInterface.ORIENTATION_NORMAL)
        } ?: ExifInterface.ORIENTATION_NORMAL

        var sampleSize = 1
        while ((srcW / sampleSize) > maxDimensionPx || (srcH / sampleSize) > maxDimensionPx) {
            sampleSize *= 2
        }
        val decodeOpts = BitmapFactory.Options().apply { inSampleSize = sampleSize }
        val decodeStream = openStream() ?: return@withContext null
        val decoded = decodeStream.use { stream ->
            BitmapFactory.decodeStream(stream, null, decodeOpts)
        } ?: return@withContext null

        applyExifOrientation(decoded, orientation).asImageBitmap()
    }.getOrNull()
}

internal fun applyExifOrientation(bitmap: Bitmap, orientation: Int): Bitmap {
    val matrix = Matrix()
    when (orientation) {
        ExifInterface.ORIENTATION_ROTATE_90 -> matrix.postRotate(90f)
        ExifInterface.ORIENTATION_ROTATE_180 -> matrix.postRotate(180f)
        ExifInterface.ORIENTATION_ROTATE_270 -> matrix.postRotate(270f)
        ExifInterface.ORIENTATION_FLIP_HORIZONTAL -> matrix.postScale(-1f, 1f)
        ExifInterface.ORIENTATION_FLIP_VERTICAL -> matrix.postScale(1f, -1f)
        ExifInterface.ORIENTATION_TRANSPOSE -> {
            matrix.postRotate(90f)
            matrix.postScale(-1f, 1f)
        }
        ExifInterface.ORIENTATION_TRANSVERSE -> {
            matrix.postRotate(270f)
            matrix.postScale(-1f, 1f)
        }
        else -> return bitmap
    }
    return runCatching {
        val transformed = Bitmap.createBitmap(bitmap, 0, 0, bitmap.width, bitmap.height, matrix, true)
        if (transformed !== bitmap) bitmap.recycle()
        transformed
    }.getOrDefault(bitmap)
}

private fun shareLightboxItemFallback(context: Context, item: LightboxImageItem): Boolean {
    if (!canShareLightboxItem(item, hasCustomShareHandler = false)) return false
    val contentUri = (item.source as? LightboxImageSource.ContentUri)
        ?.let { runCatching { Uri.parse(it.uriString) }.getOrNull() }
        ?: return false

    val sendIntent = Intent(Intent.ACTION_SEND).apply {
        type = item.mimeType.ifBlank { "image/*" }
        putExtra(Intent.EXTRA_STREAM, contentUri)
        addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
    }
    val chooser = Intent.createChooser(sendIntent, item.title ?: "Share image").apply {
        addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
    }
    return runCatching {
        context.startActivity(chooser)
        true
    }.getOrDefault(false)
}
