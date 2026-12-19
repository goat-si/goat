package si.goat.mobile.features.media

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.gestures.detectTransformGestures
import androidx.compose.foundation.gestures.detectVerticalDragGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Pause
import androidx.compose.material.icons.rounded.PlayArrow
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import kotlin.math.roundToInt
import si.goat.mobile.core.MediaKind
import si.goat.mobile.core.MediaLibraryItem
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

/**
 * Interactive media stage page, buttons, pills, and confirmation dialog for [MediaViewerOverlay].
 */
@Composable
internal fun ViewerMediaPage(
    item: MediaLibraryItem,
    loadMediaBitmap: suspend (String) -> ImageBitmap?,
    onZoomChanged: (Boolean) -> Unit,
    onVerticalDrag: (Float) -> Unit,
    onVerticalDragEnd: () -> Unit,
) {
    var bitmap by remember(item.id, item.url) { mutableStateOf<ImageBitmap?>(null) }
    var loading by remember(item.id, item.url) { mutableStateOf(!item.url.isNullOrBlank()) }
    var scale by remember(item.id) { mutableFloatStateOf(1f) }
    var offsetX by remember(item.id) { mutableFloatStateOf(0f) }
    var offsetY by remember(item.id) { mutableFloatStateOf(0f) }
    var frameSize by remember { mutableStateOf(IntSize.Zero) }
    var videoPlaying by remember(item.id) { mutableStateOf(false) }

    LaunchedEffect(item.id, item.url) {
        val url = item.url
        if (url.isNullOrBlank()) {
            bitmap = null
            loading = false
        } else {
            loading = true
            bitmap = loadMediaBitmap(url)
            loading = false
        }
    }

    Box(
        modifier = Modifier
            .fillMaxSize()
            .onSizeChanged { frameSize = it }
            .then(
                if (scale <= 1.01f) {
                    Modifier.pointerInput(item.id) {
                        detectVerticalDragGestures(
                            onVerticalDrag = { _, dragAmount -> onVerticalDrag(dragAmount) },
                            onDragEnd = onVerticalDragEnd,
                            onDragCancel = onVerticalDragEnd,
                        )
                    }
                } else {
                    Modifier
                },
            ),
        contentAlignment = Alignment.Center,
    ) {
        val loaded = bitmap
        when {
            item.url.isNullOrBlank() || (loaded == null && !loading) -> {
                Text("Media unavailable", style = MaterialTheme.typography.bodyMedium, color = Color.White)
            }
            loading -> {
                Text("Loading", style = MaterialTheme.typography.bodyMedium, color = Color.White)
            }
            item.kind == MediaKind.VIDEO -> {
                Box(modifier = Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                    if (loaded != null) {
                        Image(
                            bitmap = loaded,
                            contentDescription = item.prompt.ifBlank { "Media" },
                            contentScale = ContentScale.Fit,
                            modifier = Modifier.fillMaxSize(),
                        )
                    }
                    Surface(
                        shape = CircleShape,
                        color = Color.Black.copy(alpha = 0.65f),
                        border = BorderStroke(1.dp, Color.White.copy(alpha = 0.25f)),
                        modifier = Modifier
                            .size(64.dp)
                            .clip(CircleShape)
                            .clickable(role = Role.Button) { videoPlaying = !videoPlaying }
                            .semantics { contentDescription = if (videoPlaying) "Pause" else "Play" },
                    ) {
                        Box(contentAlignment = Alignment.Center) {
                            Icon(
                                imageVector = if (videoPlaying) Icons.Rounded.Pause else Icons.Rounded.PlayArrow,
                                contentDescription = null,
                                tint = Color.White,
                                modifier = Modifier.size(32.dp),
                            )
                        }
                    }
                    item.durationMs?.let { duration ->
                        Surface(
                            shape = CircleShape,
                            color = Color.Black.copy(alpha = 0.65f),
                            modifier = Modifier
                                .align(Alignment.BottomCenter)
                                .padding(bottom = 16.dp),
                        ) {
                            Text(
                                text = "${(duration / 1000.0).roundToInt()}s",
                                style = MaterialTheme.typography.labelMedium,
                                color = Color.White,
                                modifier = Modifier.padding(horizontal = 12.dp, vertical = 4.dp),
                            )
                        }
                    }
                }
            }
            loaded != null -> {
                Image(
                    bitmap = loaded,
                    contentDescription = item.prompt.ifBlank { "Media" },
                    contentScale = ContentScale.Fit,
                    modifier = Modifier
                        .fillMaxSize()
                        .pointerInput(item.id) {
                            detectTapGestures(
                                onDoubleTap = {
                                    val nextScale = if (scale > 1.05f) 1f else 2f
                                    scale = nextScale
                                    offsetX = 0f
                                    offsetY = 0f
                                    onZoomChanged(nextScale > 1.05f)
                                },
                            )
                        }
                        .pointerInput(item.id, frameSize) {
                            detectTransformGestures { _, pan, zoom, _ ->
                                val nextScale = (scale * zoom).coerceIn(1f, 4f)
                                scale = if (nextScale < 1.05f) 1f else nextScale
                                if (scale > 1f) {
                                    offsetX = clampZoomOffset(offsetX + pan.x, scale, frameSize.width.toFloat())
                                    offsetY = clampZoomOffset(offsetY + pan.y, scale, frameSize.height.toFloat())
                                } else {
                                    offsetX = 0f
                                    offsetY = 0f
                                }
                                onZoomChanged(scale > 1.05f)
                            }
                        }
                        .graphicsLayer {
                            scaleX = scale
                            scaleY = scale
                            translationX = offsetX
                            translationY = offsetY
                        },
                )
            }
        }
    }
}

@Composable
internal fun ViewerIconButton(
    label: String,
    icon: ImageVector,
    onClick: () -> Unit,
    selected: Boolean = false,
) {
    Box(
        modifier = Modifier
            .size(GoatTokens.MinTouchTarget)
            .clip(CircleShape)
            .clickable(role = Role.Button, onClick = onClick)
            .semantics {
                contentDescription = label
                this.selected = selected
            },
        contentAlignment = Alignment.Center,
    ) {
        Icon(
            imageVector = icon,
            contentDescription = null,
            tint = Color.White,
            modifier = Modifier.size(22.dp),
        )
    }
}

@Composable
internal fun BeforeAfterPill(
    label: String,
    selected: Boolean,
    onClick: () -> Unit,
) {
    Box(
        modifier = Modifier
            .clip(RoundedCornerShape(8.dp))
            .background(if (selected) Color.White.copy(alpha = 0.22f) else Color.Transparent)
            .clickable(role = Role.Button, onClick = onClick)
            .semantics { this.selected = selected }
            .padding(horizontal = 16.dp, vertical = 8.dp),
        contentAlignment = Alignment.Center,
    ) {
        Text(text = label, style = MaterialTheme.typography.bodyMedium, color = Color.White)
    }
}

@Composable
internal fun ViewerConfirmDialog(
    title: String,
    message: String,
    confirmLabel: String,
    destructive: Boolean,
    showCancel: Boolean = true,
    onDismiss: () -> Unit,
    onConfirm: () -> Unit,
) {
    val colors = GoatTheme.colors
    Box(
        modifier = Modifier
            .fillMaxSize()
            .background(Color.Black.copy(alpha = 0.6f))
            .clickable(role = Role.Button, onClick = onDismiss)
            .semantics { contentDescription = "Dismiss dialog" },
        contentAlignment = Alignment.Center,
    ) {
        Surface(
            shape = RoundedCornerShape(20.dp),
            color = colors.card,
            border = BorderStroke(1.dp, colors.border),
            modifier = Modifier
                .padding(horizontal = 32.dp)
                .fillMaxWidth()
                .clickable(enabled = false, onClick = {}),
        ) {
            Column(
                modifier = Modifier.padding(20.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Text(title, style = MaterialTheme.typography.titleMedium, color = colors.foreground)
                Text(message, style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted)
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.End,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    if (showCancel) {
                        Box(
                            modifier = Modifier
                                .heightIn(min = 44.dp)
                                .clip(RoundedCornerShape(10.dp))
                                .clickable(role = Role.Button, onClick = onDismiss)
                                .padding(horizontal = 16.dp, vertical = 10.dp),
                            contentAlignment = Alignment.Center,
                        ) {
                            Text("Cancel", style = MaterialTheme.typography.labelLarge, color = colors.foreground)
                        }
                    }
                    Box(
                        modifier = Modifier
                            .heightIn(min = 44.dp)
                            .clip(RoundedCornerShape(10.dp))
                            .clickable(role = Role.Button, onClick = onConfirm)
                            .padding(horizontal = 16.dp, vertical = 10.dp),
                        contentAlignment = Alignment.Center,
                    ) {
                        Text(
                            text = confirmLabel,
                            style = MaterialTheme.typography.labelLarge.copy(fontWeight = FontWeight.SemiBold),
                            color = if (destructive) colors.danger else colors.foreground,
                        )
                    }
                }
            }
        }
    }
}
