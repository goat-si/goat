package si.goat.mobile.features.media.studio

import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.Path
import android.graphics.PorterDuff
import android.graphics.PorterDuffXfermode
import java.io.ByteArrayOutputStream
import java.util.Locale
import kotlin.math.min
import kotlin.math.roundToInt
import si.goat.mobile.core.media.MediaModelCapability
import si.goat.mobile.core.media.MediaStudioMode

private const val MAX_MASK_EXPORT_SIDE_PX = 2048
private const val MIN_MASK_EXPORT_SIDE_PX = 64

enum class MediaMaskTool { BRUSH, ERASER }

enum class MediaMaskBrushSize(
    val normalizedDiameter: Float,
    val dotDiameterDp: Float,
    val shortEn: String,
    val shortKo: String,
) {
    SMALL(0.03f, 6f, "S", "소"),
    MEDIUM(0.06f, 10f, "M", "중"),
    LARGE(0.12f, 14f, "L", "대");

    fun shortLabel(locale: Locale = Locale.getDefault()): String =
        if (locale.language.equals("ko", ignoreCase = true)) shortKo else shortEn
}

data class MediaMaskPoint(val x: Float, val y: Float)

data class MediaMaskStroke(
    val tool: MediaMaskTool,
    val normalizedDiameter: Float,
    val points: List<MediaMaskPoint>,
)

/**
 * Pure immutable state for the Media Studio interactive inpainting mask canvas
 * (Web parity: `apps/web/src/slot-features/media-studio/MediaMaskPainter.tsx`).
 */
data class MediaMaskCanvasState(
    val strokes: List<MediaMaskStroke> = emptyList(),
    val activeStroke: MediaMaskStroke? = null,
    val tool: MediaMaskTool = MediaMaskTool.BRUSH,
    val brush: MediaMaskBrushSize = MediaMaskBrushSize.MEDIUM,
    /**
     * The stroke lists Clear removed, newest last. Everything painted after a Clear is newer than it, so Undo takes those
     * strokes back first and then brings the cleared ones back: Clear is one more step Undo can reverse.
     */
    val clearedStrokes: List<List<MediaMaskStroke>> = emptyList(),
) {
    val canUndo: Boolean get() = strokes.isNotEmpty() || clearedStrokes.isNotEmpty()
    val canClear: Boolean get() = strokes.isNotEmpty() || activeStroke != null
    val hasEffectiveMask: Boolean get() = strokes.any { it.tool == MediaMaskTool.BRUSH && it.points.isNotEmpty() }

    /** True while closing would lose work: painted strokes, one being painted, or a Clear that Undo could still reverse. */
    val hasUnsavedStrokes: Boolean get() = strokes.isNotEmpty() || activeStroke != null || clearedStrokes.isNotEmpty()

    val allVisibleStrokes: List<MediaMaskStroke>
        get() = if (activeStroke != null) strokes + activeStroke else strokes

    fun selectTool(next: MediaMaskTool): MediaMaskCanvasState = copy(tool = next)

    fun selectBrush(next: MediaMaskBrushSize): MediaMaskCanvasState = copy(brush = next)

    fun beginStroke(x: Float, y: Float): MediaMaskCanvasState {
        val pt = clampPoint(x, y)
        return copy(activeStroke = MediaMaskStroke(tool = tool, normalizedDiameter = brush.normalizedDiameter, points = listOf(pt)))
    }

    fun appendPoint(x: Float, y: Float): MediaMaskCanvasState {
        val current = activeStroke ?: return beginStroke(x, y)
        val pt = clampPoint(x, y)
        val last = current.points.lastOrNull()
        if (last != null && last.x == pt.x && last.y == pt.y) return this
        return copy(activeStroke = current.copy(points = current.points + pt))
    }

    fun finishStroke(): MediaMaskCanvasState {
        val done = activeStroke ?: return this
        if (done.points.isEmpty()) return copy(activeStroke = null)
        return copy(strokes = strokes + done, activeStroke = null)
    }

    fun cancelActiveStroke(): MediaMaskCanvasState =
        if (activeStroke == null) this else copy(activeStroke = null)

    fun undo(): MediaMaskCanvasState = when {
        strokes.isNotEmpty() -> copy(strokes = strokes.dropLast(1), activeStroke = null)
        clearedStrokes.isNotEmpty() -> copy(strokes = clearedStrokes.last(), clearedStrokes = clearedStrokes.dropLast(1), activeStroke = null)
        else -> this
    }

    fun clear(): MediaMaskCanvasState =
        if (!canClear) {
            this
        } else {
            copy(
                strokes = emptyList(),
                activeStroke = null,
                clearedStrokes = if (strokes.isEmpty()) clearedStrokes else clearedStrokes + listOf(strokes),
            )
        }

    private fun clampPoint(x: Float, y: Float): MediaMaskPoint =
        MediaMaskPoint(x.coerceIn(0f, 1f), y.coerceIn(0f, 1f))
}

/** True when the current draft is editing an image on a model that supports an inpainting mask. */
fun canEditMediaMask(draft: MediaStudioDraft, model: MediaModelCapability?): Boolean =
    draft.mode == MediaStudioMode.EDIT && model?.supportsMask == true && draft.references.isNotEmpty()

/** Computes bounded mask PNG output dimensions preserving source aspect ratio. */
internal fun computeBoundedMaskDimensions(sourceWidth: Int, sourceHeight: Int): Pair<Int, Int> {
    val safeW = sourceWidth.coerceAtLeast(MIN_MASK_EXPORT_SIDE_PX)
    val safeH = sourceHeight.coerceAtLeast(MIN_MASK_EXPORT_SIDE_PX)
    val maxSide = maxOf(safeW, safeH)
    if (maxSide <= MAX_MASK_EXPORT_SIDE_PX) return safeW to safeH
    val scale = MAX_MASK_EXPORT_SIDE_PX.toFloat() / maxSide.toFloat()
    val outW = (safeW * scale).roundToInt().coerceIn(MIN_MASK_EXPORT_SIDE_PX, MAX_MASK_EXPORT_SIDE_PX)
    val outH = (safeH * scale).roundToInt().coerceIn(MIN_MASK_EXPORT_SIDE_PX, MAX_MASK_EXPORT_SIDE_PX)
    return outW to outH
}

/**
 * Renders an inpainting mask PNG matching Web `MediaMaskPainter.tsx`:
 * opaque black (`#FF000000`) marks protected/kept pixels, while brush strokes punch
 * transparent (`#00000000`, alpha = 0) editable regions, and eraser strokes restore opaque black.
 */
internal fun exportMaskPngBytes(
    sourceWidth: Int,
    sourceHeight: Int,
    strokes: List<MediaMaskStroke>,
): ByteArray? {
    if (strokes.none { it.tool == MediaMaskTool.BRUSH && it.points.isNotEmpty() }) return null
    val (outW, outH) = computeBoundedMaskDimensions(sourceWidth, sourceHeight)
    val bitmap = Bitmap.createBitmap(outW, outH, Bitmap.Config.ARGB_8888)
    return try {
        val canvas = Canvas(bitmap)
        canvas.drawColor(Color.BLACK)
        val minDim = min(outW, outH).toFloat()
        val brushPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            style = Paint.Style.STROKE
            strokeCap = Paint.Cap.ROUND
            strokeJoin = Paint.Join.ROUND
            color = Color.TRANSPARENT
            xfermode = PorterDuffXfermode(PorterDuff.Mode.CLEAR)
        }
        val brushDotPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            style = Paint.Style.FILL
            color = Color.TRANSPARENT
            xfermode = PorterDuffXfermode(PorterDuff.Mode.CLEAR)
        }
        val eraserPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            style = Paint.Style.STROKE
            strokeCap = Paint.Cap.ROUND
            strokeJoin = Paint.Join.ROUND
            color = Color.BLACK
            xfermode = PorterDuffXfermode(PorterDuff.Mode.SRC_OVER)
        }
        val eraserDotPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            style = Paint.Style.FILL
            color = Color.BLACK
            xfermode = PorterDuffXfermode(PorterDuff.Mode.SRC_OVER)
        }

        for (stroke in strokes) {
            if (stroke.points.isEmpty()) continue
            val strokePx = (stroke.normalizedDiameter * minDim).coerceAtLeast(2f)
            val isBrush = stroke.tool == MediaMaskTool.BRUSH
            if (stroke.points.size == 1) {
                val p = stroke.points.first()
                canvas.drawCircle(p.x * outW, p.y * outH, strokePx / 2f, if (isBrush) brushDotPaint else eraserDotPaint)
            } else {
                val path = Path().apply {
                    val first = stroke.points.first()
                    moveTo(first.x * outW, first.y * outH)
                    for (i in 1 until stroke.points.size) {
                        val pt = stroke.points[i]
                        lineTo(pt.x * outW, pt.y * outH)
                    }
                }
                val paint = (if (isBrush) brushPaint else eraserPaint).apply { strokeWidth = strokePx }
                canvas.drawPath(path, paint)
            }
        }

        val out = ByteArrayOutputStream()
        if (!bitmap.compress(Bitmap.CompressFormat.PNG, 100, out)) null else out.toByteArray()
    } finally {
        bitmap.recycle()
    }
}

internal object MediaMaskStrings {
    private fun isKo(locale: Locale = Locale.getDefault()): Boolean =
        locale.language.equals("ko", ignoreCase = true)

    fun maskPillLabel(hasMask: Boolean, locale: Locale = Locale.getDefault()): String = when {
        isKo(locale) && hasMask -> "마스크 적용됨"
        isKo(locale) -> "마스크"
        hasMask -> "Mask \u00b7 Active"
        else -> "Mask"
    }

    fun clearMaskA11y(locale: Locale = Locale.getDefault()): String =
        if (isKo(locale)) "마스크 지우기" else "Clear mask"

    fun title(locale: Locale = Locale.getDefault()): String =
        if (isKo(locale)) "마스크 편집" else "Edit mask"

    fun hint(locale: Locale = Locale.getDefault()): String =
        if (isKo(locale)) "수정할 영역을 브러시로 칠하세요" else "Paint the area you want to edit"

    fun brush(locale: Locale = Locale.getDefault()): String =
        if (isKo(locale)) "브러시" else "Brush"

    fun eraser(locale: Locale = Locale.getDefault()): String =
        if (isKo(locale)) "지우개" else "Eraser"

    fun undo(locale: Locale = Locale.getDefault()): String =
        if (isKo(locale)) "실행 취소" else "Undo"

    fun clear(locale: Locale = Locale.getDefault()): String =
        if (isKo(locale)) "초기화" else "Clear"

    fun cancel(locale: Locale = Locale.getDefault()): String =
        if (isKo(locale)) "취소" else "Cancel"

    fun done(locale: Locale = Locale.getDefault()): String =
        if (isKo(locale)) "완료" else "Done"

    fun uploadFailed(locale: Locale = Locale.getDefault()): String =
        if (isKo(locale)) "마스크를 업로드하지 못했습니다. 다시 시도하세요." else "Could not upload mask. Please try again."

    fun discardTitle(locale: Locale = Locale.getDefault()): String =
        if (isKo(locale)) "마스크를 버릴까요?" else "Discard this mask?"

    fun discardMessage(locale: Locale = Locale.getDefault()): String =
        if (isKo(locale)) "칠한 영역은 저장되지 않았으며 사라집니다." else "What you painted is not saved and will be lost."

    fun discard(locale: Locale = Locale.getDefault()): String =
        if (isKo(locale)) "버리기" else "Discard"

    fun keepEditing(locale: Locale = Locale.getDefault()): String =
        if (isKo(locale)) "계속 편집" else "Keep editing"
}
