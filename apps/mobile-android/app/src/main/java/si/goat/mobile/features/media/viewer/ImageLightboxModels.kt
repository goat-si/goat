package si.goat.mobile.features.media.viewer

import android.net.Uri
import androidx.compose.ui.graphics.ImageBitmap
import kotlin.math.abs
import kotlin.math.max
import kotlin.math.min

/** Pure zoom, pan, drag-to-dismiss, and multi-image pager math for [ImageLightboxView]. */
object LightboxMath {
    const val MIN_ZOOM: Float = 1f
    const val MAX_ZOOM: Float = 4f
    const val DOUBLE_TAP_ZOOM: Float = 2.5f
    const val ZOOM_EPSILON: Float = 0.01f
    const val DEFAULT_DISMISS_THRESHOLD_PX: Float = 160f
    const val MIN_SCRIM_ALPHA: Float = 0.35f
    const val DEFAULT_DECODE_MAX_DIMENSION_PX: Int = 2048

    fun clampZoom(scale: Float): Float = if (!scale.isFinite()) MIN_ZOOM else scale.coerceIn(MIN_ZOOM, MAX_ZOOM)

    fun isZoomed(scale: Float): Boolean = scale.isFinite() && scale > MIN_ZOOM + ZOOM_EPSILON

    fun toggleDoubleTapZoom(currentScale: Float): Float = if (isZoomed(currentScale)) MIN_ZOOM else DOUBLE_TAP_ZOOM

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
        if (!isZoomed(safeScale) || viewportWidth <= 0f || viewportHeight <= 0f) return 0f to 0f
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
    ): Boolean = !isZoomed(scale) && dragOffsetY.isFinite() && thresholdPx.isFinite() && thresholdPx > 0f &&
        abs(dragOffsetY) >= thresholdPx

    fun dismissScrimAlpha(
        dragOffsetY: Float,
        thresholdPx: Float = DEFAULT_DISMISS_THRESHOLD_PX,
        scale: Float = MIN_ZOOM,
    ): Float {
        if (isZoomed(scale) || !dragOffsetY.isFinite() || !thresholdPx.isFinite() || thresholdPx <= 0f) return 1f
        val progress = (abs(dragOffsetY) / (thresholdPx * 1.5f)).coerceIn(0f, 1f)
        return (1f - progress * (1f - MIN_SCRIM_ALPHA)).coerceIn(MIN_SCRIM_ALPHA, 1f)
    }

    fun clampPageIndex(index: Int, count: Int): Int = if (count <= 0) 0 else index.coerceIn(0, count - 1)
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
    val isZoomed: Boolean get() = LightboxMath.isZoomed(scale)
    val currentItem: LightboxImageItem? get() = images.getOrNull(LightboxMath.clampPageIndex(currentIndex, images.size))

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
            rawX, rawY, nextScale, viewportWidth, viewportHeight, imageWidth, imageHeight,
        )
        return copy(scale = nextScale, offsetX = clampedX, offsetY = clampedY, verticalDragOffsetY = 0f)
    }

    fun toggleDoubleTap(): ImageLightboxState = copy(
        scale = LightboxMath.toggleDoubleTapZoom(scale),
        offsetX = 0f,
        offsetY = 0f,
        verticalDragOffsetY = 0f,
    )

    fun updateVerticalDrag(deltaY: Float): ImageLightboxState =
        if (isZoomed || !deltaY.isFinite()) copy(verticalDragOffsetY = 0f)
        else copy(verticalDragOffsetY = verticalDragOffsetY + deltaY)

    fun releaseVerticalDrag(thresholdPx: Float = LightboxMath.DEFAULT_DISMISS_THRESHOLD_PX): Pair<ImageLightboxState, Boolean> {
        val shouldDismiss = LightboxMath.shouldDismissOnVerticalDrag(verticalDragOffsetY, thresholdPx, scale)
        return copy(verticalDragOffsetY = 0f) to shouldDismiss
    }

    fun selectPage(index: Int): ImageLightboxState = copy(
        currentIndex = LightboxMath.clampPageIndex(index, images.size),
        scale = LightboxMath.MIN_ZOOM,
        offsetX = 0f,
        offsetY = 0f,
        verticalDragOffsetY = 0f,
    )

    fun toggleChrome(): ImageLightboxState = copy(chromeVisible = !chromeVisible)

    fun withUpdatedImages(nextImages: List<LightboxImageItem>, startIndex: Int = 0): ImageLightboxState {
        val sameEntryIds = images.size == nextImages.size && images.indices.all { images[it].id == nextImages[it].id }
        return if (sameEntryIds) copy(images = nextImages) else initial(nextImages, startIndex)
    }

    companion object {
        fun initial(images: List<LightboxImageItem>, startIndex: Int = 0): ImageLightboxState =
            ImageLightboxState(images = images, currentIndex = LightboxMath.clampPageIndex(startIndex, images.size))
    }
}

internal fun lightboxEntryIds(images: List<LightboxImageItem>): List<String> = images.map { it.id }

internal fun canShareLightboxItem(item: LightboxImageItem?, hasCustomShareHandler: Boolean): Boolean {
    if (item == null) return false
    if (hasCustomShareHandler) return true
    val contentUri = item.source as? LightboxImageSource.ContentUri ?: return false
    val parsed = runCatching { Uri.parse(contentUri.uriString) }.getOrNull() ?: return false
    return parsed.scheme.equals("content", ignoreCase = true) && !parsed.authority.isNullOrBlank()
}
