package si.goat.mobile.features.liveview.remotebrowser

import kotlin.math.roundToInt

/**
 * Pure local zoom & pan state for the Remote Browser viewport, 1:1 mirror of iOS `RemoteBrowserViewportZoom.swift`.
 * Keeps `1.0x` silent (`showsResetChip == false`, `PHIL-02`) and maps zoomed 1-finger touches back to exact
 * unzoomed container coordinates before `mapRemoteBrowserTouch`.
 */
data class RemoteBrowserViewportZoomState(
    val scale: Float = MIN_SCALE,
    val offsetX: Float = 0f,
    val offsetY: Float = 0f,
) {
    val showsResetChip: Boolean get() = scale > RESET_CHIP_THRESHOLD
    val zoomPercentLabel: String get() = "${(scale * 100f).roundToInt()}%"

    fun toggledDoubleTap(tapX: Float, tapY: Float, width: Float, height: Float): RemoteBrowserViewportZoomState {
        if (showsResetChip) return IDENTITY
        val cx = width / 2f
        val cy = height / 2f
        val target = DOUBLE_TAP_SCALE
        return clamped(
            scale = target,
            offsetX = (cx - tapX) * (target - 1f),
            offsetY = (cy - tapY) * (target - 1f),
            width = width,
            height = height,
        )
    }

    fun applying(
        zoomFactor: Float,
        panX: Float,
        panY: Float,
        width: Float,
        height: Float,
    ): RemoteBrowserViewportZoomState = clamped(
        scale = scale * zoomFactor,
        offsetX = offsetX + panX,
        offsetY = offsetY + panY,
        width = width,
        height = height,
    )

    /**
     * Inverse transform from visible screen coordinates inside the viewport box back into unzoomed content coordinates:
     * `screen = center + (content - center) * scale + offset` => `content = center + (screen - center - offset) / scale`.
     */
    fun inversePoint(x: Double, y: Double, width: Double, height: Double): Pair<Double, Double> {
        if (!showsResetChip || width <= 0.0 || height <= 0.0) return x to y
        val cx = width / 2.0
        val cy = height / 2.0
        val contentX = (cx + (x - cx - offsetX) / scale).coerceIn(0.0, width)
        val contentY = (cy + (y - cy - offsetY) / scale).coerceIn(0.0, height)
        return contentX to contentY
    }

    companion object {
        const val MIN_SCALE: Float = 1f
        const val MAX_SCALE: Float = 4f
        const val DOUBLE_TAP_SCALE: Float = 2.2f
        const val RESET_CHIP_THRESHOLD: Float = 1.01f
        val IDENTITY: RemoteBrowserViewportZoomState = RemoteBrowserViewportZoomState()

        fun clamped(
            scale: Float,
            offsetX: Float,
            offsetY: Float,
            width: Float,
            height: Float,
        ): RemoteBrowserViewportZoomState {
            val safeScale = if (scale.isFinite()) scale.coerceIn(MIN_SCALE, MAX_SCALE) else MIN_SCALE
            if (safeScale <= RESET_CHIP_THRESHOLD || width <= 0f || height <= 0f) return IDENTITY
            val maxX = (width * (safeScale - 1f)) / 2f
            val maxY = (height * (safeScale - 1f)) / 2f
            val clampedX = if (offsetX.isFinite()) offsetX.coerceIn(-maxX, maxX) else 0f
            val clampedY = if (offsetY.isFinite()) offsetY.coerceIn(-maxY, maxY) else 0f
            return RemoteBrowserViewportZoomState(safeScale, clampedX, clampedY)
        }
    }
}
