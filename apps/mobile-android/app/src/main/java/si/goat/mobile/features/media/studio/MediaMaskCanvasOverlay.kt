package si.goat.mobile.features.media.studio

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.Backspace
import androidx.compose.material.icons.automirrored.rounded.Undo
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.outlined.Brush
import androidx.compose.material.icons.outlined.DeleteSweep
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.BlendMode
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.CompositingStrategy
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import java.util.Locale
import kotlin.math.min
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import si.goat.mobile.designsystem.components.GoatConfirmDialog
import si.goat.mobile.designsystem.components.rememberDiscardGuard
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.richcontent.media.darkOverlayBackground

internal const val MEDIA_MASK_CANVAS_TAG = "media-mask-canvas"

/**
 * Fullscreen interactive Media Studio inpainting mask painter with Brush, Eraser,
 * brush size (S/M/L), Undo, Clear, and PNG export matching Web `MediaMaskPainter.tsx`.
 * Clear sits apart from Undo and Done and Undo reverses it; × and Back ask before painted strokes are thrown away.
 */
@Composable
internal fun MediaMaskCanvasOverlay(
    sourcePreviewPath: String,
    loadBitmap: suspend (String) -> ImageBitmap?,
    onCancel: () -> Unit,
    onExportMask: suspend (ByteArray) -> Boolean,
) {
    val locale = LocalConfiguration.current.locales[0] ?: Locale.getDefault()
    val scope = rememberCoroutineScope()
    var sourceBitmap by remember(sourcePreviewPath) { mutableStateOf<ImageBitmap?>(null) }
    var canvasState by remember(sourcePreviewPath) { mutableStateOf(MediaMaskCanvasState()) }
    var saving by remember { mutableStateOf(false) }
    var errorMessage by remember { mutableStateOf<String?>(null) }

    LaunchedEffect(sourcePreviewPath) {
        sourceBitmap = loadBitmap(sourcePreviewPath)
    }

    // Done closes through onCancel after a successful upload; only the person leaving goes through the guard.
    val discardGuard = rememberDiscardGuard(isDirty = canvasState.hasUnsavedStrokes, isBusy = saving, onClose = onCancel)
    BackHandler(enabled = !saving, onBack = discardGuard::close)
    if (discardGuard.isAsking) {
        GoatConfirmDialog(
            title = MediaMaskStrings.discardTitle(locale),
            message = MediaMaskStrings.discardMessage(locale),
            confirmLabel = MediaMaskStrings.discard(locale),
            dismissLabel = MediaMaskStrings.keepEditing(locale),
            onConfirm = discardGuard::discard,
            onDismiss = discardGuard::keepEditing,
        )
    }

    Box(
        modifier = Modifier
            .fillMaxSize()
            .darkOverlayBackground(Color.Black.copy(alpha = 0.94f))
            .statusBarsPadding()
            .navigationBarsPadding(),
    ) {
        Column(modifier = Modifier.fillMaxSize()) {
            MaskTopBar(
                locale = locale,
                canUndo = canvasState.canUndo && !saving,
                canDone = canvasState.hasEffectiveMask && sourceBitmap != null && !saving,
                saving = saving,
                onCancel = discardGuard::close,
                onUndo = {
                    errorMessage = null
                    canvasState = canvasState.undo()
                },
                onDone = {
                    val bmp = sourceBitmap ?: return@MaskTopBar
                    if (saving || !canvasState.hasEffectiveMask) return@MaskTopBar
                    saving = true
                    errorMessage = null
                    val committed = canvasState.strokes
                    scope.launch {
                        val pngBytes = withContext(Dispatchers.Default) {
                            exportMaskPngBytes(bmp.width, bmp.height, committed)
                        }
                        val ok = if (pngBytes != null) onExportMask(pngBytes) else false
                        saving = false
                        if (ok) onCancel() else errorMessage = MediaMaskStrings.uploadFailed(locale)
                    }
                },
            )

            Text(
                text = MediaMaskStrings.hint(locale),
                style = MaterialTheme.typography.bodySmall,
                color = Color.White.copy(alpha = 0.72f),
                modifier = Modifier
                    .align(Alignment.CenterHorizontally)
                    .padding(bottom = 8.dp),
            )

            Box(
                modifier = Modifier
                    .weight(1f)
                    .fillMaxWidth()
                    .padding(horizontal = 16.dp, vertical = 8.dp),
                contentAlignment = Alignment.Center,
            ) {
                val bmp = sourceBitmap
                if (bmp == null) {
                    CircularProgressIndicator(color = Color.White, strokeWidth = 2.dp)
                } else {
                    val ratio = (bmp.width.toFloat() / bmp.height.coerceAtLeast(1).toFloat()).coerceIn(0.25f, 4f)
                    Box(
                        modifier = Modifier
                            .aspectRatio(ratio)
                            .clip(RoundedCornerShape(14.dp))
                            .border(1.dp, Color.White.copy(alpha = 0.16f), RoundedCornerShape(14.dp)),
                    ) {
                        Image(
                            bitmap = bmp,
                            contentDescription = null,
                            contentScale = ContentScale.FillBounds,
                            modifier = Modifier.fillMaxSize(),
                        )
                        Canvas(
                            modifier = Modifier
                                .fillMaxSize()
                                .testTag(MEDIA_MASK_CANVAS_TAG)
                                .graphicsLayer(compositingStrategy = CompositingStrategy.Offscreen)
                                .pointerInput(saving) {
                                    if (saving) return@pointerInput
                                    awaitEachGesture {
                                        val down = awaitFirstDown(requireUnconsumed = false)
                                        down.consume()
                                        val w = size.width.coerceAtLeast(1).toFloat()
                                        val h = size.height.coerceAtLeast(1).toFloat()
                                        canvasState = canvasState.beginStroke(down.position.x / w, down.position.y / h)
                                        var canceled = false
                                        while (true) {
                                            val event = awaitPointerEvent()
                                            val change = event.changes.firstOrNull { it.id == down.id } ?: break
                                            if (!change.pressed) {
                                                change.consume()
                                                break
                                            }
                                            if (change.isConsumed) {
                                                canceled = true
                                                break
                                            }
                                            change.consume()
                                            canvasState = canvasState.appendPoint(change.position.x / w, change.position.y / h)
                                        }
                                        canvasState = if (canceled) {
                                            canvasState.cancelActiveStroke()
                                        } else {
                                            canvasState.finishStroke()
                                        }
                                    }
                                },
                        ) {
                            val minDim = min(size.width, size.height)
                            val maskTint = Color.White.copy(alpha = 0.55f)
                            for (stroke in canvasState.allVisibleStrokes) {
                                if (stroke.points.isEmpty()) continue
                                val strokePx = (stroke.normalizedDiameter * minDim).coerceAtLeast(4f)
                                val blend = if (stroke.tool == MediaMaskTool.BRUSH) BlendMode.SrcOver else BlendMode.Clear
                                val color = if (stroke.tool == MediaMaskTool.BRUSH) maskTint else Color.Transparent
                                if (stroke.points.size == 1) {
                                    val p = stroke.points.first()
                                    drawCircle(
                                        color = color,
                                        radius = strokePx / 2f,
                                        center = Offset(p.x * size.width, p.y * size.height),
                                        blendMode = blend,
                                    )
                                } else {
                                    val path = Path().apply {
                                        val first = stroke.points.first()
                                        moveTo(first.x * size.width, first.y * size.height)
                                        for (i in 1 until stroke.points.size) {
                                            val pt = stroke.points[i]
                                            lineTo(pt.x * size.width, pt.y * size.height)
                                        }
                                    }
                                    drawPath(
                                        path = path,
                                        color = color,
                                        style = Stroke(
                                            width = strokePx,
                                            cap = StrokeCap.Round,
                                            join = StrokeJoin.Round,
                                        ),
                                        blendMode = blend,
                                    )
                                }
                            }
                        }
                    }
                }
            }

            errorMessage?.let { msg ->
                Text(
                    text = msg,
                    style = MaterialTheme.typography.bodySmall,
                    color = Color(0xFFFF8A80),
                    modifier = Modifier
                        .align(Alignment.CenterHorizontally)
                        .padding(horizontal = 20.dp, vertical = 4.dp),
                )
            }

            // Clear stays out of the top bar, away from Undo and Done, and Undo brings the strokes back.
            MaskClearAction(
                label = MediaMaskStrings.clear(locale),
                enabled = canvasState.canClear && !saving,
                onClick = {
                    errorMessage = null
                    canvasState = canvasState.clear()
                },
                modifier = Modifier.align(Alignment.CenterHorizontally),
            )

            MaskToolDock(
                locale = locale,
                tool = canvasState.tool,
                brush = canvasState.brush,
                enabled = !saving,
                onSelectTool = { canvasState = canvasState.selectTool(it) },
                onSelectBrush = { canvasState = canvasState.selectBrush(it) },
            )
        }
    }
}

@Composable
private fun MaskTopBar(
    locale: Locale,
    canUndo: Boolean,
    canDone: Boolean,
    saving: Boolean,
    onCancel: () -> Unit,
    onUndo: () -> Unit,
    onDone: () -> Unit,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 12.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        MaskIconAction(
            icon = Icons.Filled.Close,
            label = MediaMaskStrings.cancel(locale),
            enabled = !saving,
            onClick = onCancel,
        )
        Text(
            text = MediaMaskStrings.title(locale),
            style = MaterialTheme.typography.titleMedium.copy(fontWeight = FontWeight.SemiBold),
            color = Color.White,
            modifier = Modifier.weight(1f),
        )
        MaskIconAction(
            icon = Icons.AutoMirrored.Rounded.Undo,
            label = MediaMaskStrings.undo(locale),
            enabled = canUndo,
            onClick = onUndo,
        )
        val doneLabel = MediaMaskStrings.done(locale)
        Surface(
            shape = CircleShape,
            color = if (canDone) Color.White else Color.White.copy(alpha = 0.2f),
            modifier = Modifier
                .heightIn(min = 38.dp)
                .clip(CircleShape)
                .clickable(enabled = canDone, role = Role.Button, onClick = onDone)
                .semantics { contentDescription = doneLabel },
        ) {
            Box(
                modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp),
                contentAlignment = Alignment.Center,
            ) {
                if (saving) {
                    CircularProgressIndicator(
                        modifier = Modifier.size(16.dp),
                        strokeWidth = 2.dp,
                        color = Color.Black,
                    )
                } else {
                    Text(
                        text = doneLabel,
                        style = MaterialTheme.typography.labelLarge.copy(fontWeight = FontWeight.SemiBold),
                        color = if (canDone) Color.Black else Color.White.copy(alpha = 0.55f),
                    )
                }
            }
        }
    }
}

@Composable
private fun MaskIconAction(
    icon: androidx.compose.ui.graphics.vector.ImageVector,
    label: String,
    enabled: Boolean,
    onClick: () -> Unit,
) {
    Box(
        modifier = Modifier
            .size(GoatTokens.MinTouchTarget)
            .clip(CircleShape)
            .alpha(if (enabled) 1f else 0.35f)
            .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
            .semantics { contentDescription = label },
        contentAlignment = Alignment.Center,
    ) {
        Icon(imageVector = icon, contentDescription = null, tint = Color.White, modifier = Modifier.size(20.dp))
    }
}

/** Clear with its name written out, below the picture and away from Undo and Done. */
@Composable
private fun MaskClearAction(label: String, enabled: Boolean, onClick: () -> Unit, modifier: Modifier = Modifier) {
    Row(
        modifier = modifier
            .heightIn(min = GoatTokens.MinTouchTarget)
            .clip(CircleShape)
            .alpha(if (enabled) 1f else 0.35f)
            .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
            .semantics(mergeDescendants = true) {}
            .padding(horizontal = 16.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Icon(imageVector = Icons.Outlined.DeleteSweep, contentDescription = null, tint = Color.White, modifier = Modifier.size(18.dp))
        Text(text = label, style = MaterialTheme.typography.labelLarge, color = Color.White)
    }
}

@Composable
private fun MaskToolDock(
    locale: Locale,
    tool: MediaMaskTool,
    brush: MediaMaskBrushSize,
    enabled: Boolean,
    onSelectTool: (MediaMaskTool) -> Unit,
    onSelectBrush: (MediaMaskBrushSize) -> Unit,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.SpaceBetween,
    ) {
        Surface(
            shape = CircleShape,
            color = Color.White.copy(alpha = 0.1f),
            border = BorderStroke(1.dp, Color.White.copy(alpha = 0.16f)),
        ) {
            Row(modifier = Modifier.padding(4.dp), horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                ToolSegmentChip(
                    icon = Icons.Outlined.Brush,
                    label = MediaMaskStrings.brush(locale),
                    isSelected = tool == MediaMaskTool.BRUSH,
                    enabled = enabled,
                    onClick = { onSelectTool(MediaMaskTool.BRUSH) },
                )
                ToolSegmentChip(
                    icon = Icons.AutoMirrored.Outlined.Backspace,
                    label = MediaMaskStrings.eraser(locale),
                    isSelected = tool == MediaMaskTool.ERASER,
                    enabled = enabled,
                    onClick = { onSelectTool(MediaMaskTool.ERASER) },
                )
            }
        }

        Surface(
            shape = CircleShape,
            color = Color.White.copy(alpha = 0.1f),
            border = BorderStroke(1.dp, Color.White.copy(alpha = 0.16f)),
        ) {
            Row(modifier = Modifier.padding(4.dp), horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                MediaMaskBrushSize.entries.forEach { sizeOption ->
                    val isSelected = brush == sizeOption
                    val shortLabel = sizeOption.shortLabel(locale)
                    Surface(
                        shape = CircleShape,
                        color = if (isSelected) Color.White else Color.Transparent,
                        modifier = Modifier
                            .heightIn(min = 36.dp)
                            .clip(CircleShape)
                            .clickable(enabled = enabled, role = Role.RadioButton) { onSelectBrush(sizeOption) }
                            .semantics {
                                selected = isSelected
                                contentDescription = shortLabel
                            },
                    ) {
                        Row(
                            modifier = Modifier.padding(horizontal = 10.dp, vertical = 6.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(5.dp),
                        ) {
                            Box(
                                modifier = Modifier
                                    .size(sizeOption.dotDiameterDp.dp)
                                    .clip(CircleShape)
                                    .background(if (isSelected) Color.Black else Color.White),
                            )
                            Text(
                                text = shortLabel,
                                style = MaterialTheme.typography.labelSmall.copy(fontWeight = FontWeight.SemiBold),
                                color = if (isSelected) Color.Black else Color.White,
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun ToolSegmentChip(
    icon: androidx.compose.ui.graphics.vector.ImageVector,
    label: String,
    isSelected: Boolean,
    enabled: Boolean,
    onClick: () -> Unit,
) {
    Surface(
        shape = CircleShape,
        color = if (isSelected) Color.White else Color.Transparent,
        modifier = Modifier
            .heightIn(min = 36.dp)
            .clip(CircleShape)
            .clickable(enabled = enabled, role = Role.RadioButton, onClick = onClick)
            .semantics {
                selected = isSelected
                contentDescription = label
            },
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(5.dp),
        ) {
            Icon(
                imageVector = icon,
                contentDescription = null,
                tint = if (isSelected) Color.Black else Color.White,
                modifier = Modifier.size(15.dp),
            )
            Text(
                text = label,
                style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.SemiBold),
                color = if (isSelected) Color.Black else Color.White,
            )
        }
    }
}
