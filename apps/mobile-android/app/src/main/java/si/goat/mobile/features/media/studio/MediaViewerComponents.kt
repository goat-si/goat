package si.goat.mobile.features.media.studio

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.calculatePan
import androidx.compose.foundation.gestures.calculateZoom
import androidx.compose.foundation.gestures.detectTapGestures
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
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.input.pointer.positionChanged
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.core.media.MediaHostCalls
import si.goat.mobile.core.media.MediaKind
import si.goat.mobile.core.media.MediaLibraryItem
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/** Above this scale a photo counts as zoomed in, and a one-finger drag pans it. */
internal const val MEDIA_ZOOM_ENGAGED_SCALE = 1.01f

/**
 * Whether the photo's own zoom and pan take a touch. At fit size a one-finger drag belongs to the pager (sideways) and to
 * drag-to-dismiss (down), so only a pinch, or any drag on a zoomed photo, is the photo's.
 */
internal fun mediaViewerOwnsTransform(pressedPointers: Int, scale: Float): Boolean =
    pressedPointers >= 2 || scale > MEDIA_ZOOM_ENGAGED_SCALE

/**
 * Interactive media stage page, buttons, pills, and confirmation dialog for [MediaViewerOverlay].
 */
@Composable
internal fun ViewerMediaPage(
    item: MediaLibraryItem,
    active: Boolean,
    environmentId: String,
    hostCalls: MediaHostCalls,
    loadMediaBitmap: suspend (String) -> ImageBitmap?,
    onZoomChanged: (Boolean) -> Unit,
    onVerticalDrag: (Float) -> Unit,
    onVerticalDragEnd: () -> Unit,
) {
    val url = item.url
    if (url.isNullOrBlank()) {
        Box(
            modifier = Modifier
                .fillMaxSize()
                .pointerInput(item.id) {
                    detectVerticalDragGestures(
                        onVerticalDrag = { _, dragAmount -> onVerticalDrag(dragAmount) },
                        onDragEnd = onVerticalDragEnd,
                        onDragCancel = onVerticalDragEnd,
                    )
                },
            contentAlignment = Alignment.Center,
        ) {
            Text(
                stringResource(R.string.a8_media_unavailable),
                style = MaterialTheme.typography.bodyMedium,
                color = Color.White,
            )
        }
        return
    }

    if (item.kind == MediaKind.VIDEO) {
        Box(
            modifier = Modifier
                .fillMaxSize()
                .pointerInput(item.id) {
                    detectVerticalDragGestures(
                        onVerticalDrag = { _, dragAmount -> onVerticalDrag(dragAmount) },
                        onDragEnd = onVerticalDragEnd,
                        onDragCancel = onVerticalDragEnd,
                    )
                },
            contentAlignment = Alignment.Center,
        ) {
            MediaVideoPlayerView(
                item = item,
                url = url,
                active = active,
                environmentId = environmentId,
                hostCalls = hostCalls,
                modifier = Modifier.fillMaxSize(),
            )
        }
        return
    }

    var bitmap by remember(item.id, url) { mutableStateOf<ImageBitmap?>(null) }
    var loading by remember(item.id, url) { mutableStateOf(true) }
    var scale by remember(item.id) { mutableFloatStateOf(1f) }
    var offsetX by remember(item.id) { mutableFloatStateOf(0f) }
    var offsetY by remember(item.id) { mutableFloatStateOf(0f) }
    var frameSize by remember { mutableStateOf(IntSize.Zero) }

    LaunchedEffect(item.id, url) {
        loading = true
        bitmap = loadMediaBitmap(url)
        loading = false
    }

    Box(
        modifier = Modifier
            .fillMaxSize()
            .onSizeChanged { frameSize = it }
            .then(
                if (scale <= MEDIA_ZOOM_ENGAGED_SCALE) {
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
            loaded == null && !loading -> {
                Text(
                    stringResource(R.string.a8_media_unavailable),
                    style = MaterialTheme.typography.bodyMedium,
                    color = Color.White,
                )
            }
            loading -> {
                Text(
                    stringResource(R.string.a8_media_loading),
                    style = MaterialTheme.typography.bodyMedium,
                    color = Color.White,
                )
            }
            loaded != null -> {
                Image(
                    bitmap = loaded,
                    contentDescription = item.prompt.ifBlank { stringResource(R.string.a8_media_title) },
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
                            // detectTransformGestures would take every one-finger drag past the touch slop, also at fit
                            // size, and the pager and drag-to-dismiss above would never see it.
                            awaitEachGesture {
                                awaitFirstDown(requireUnconsumed = false)
                                do {
                                    val event = awaitPointerEvent()
                                    val pressed = event.changes.count { it.pressed }
                                    if (pressed > 0 && mediaViewerOwnsTransform(pressed, scale)) {
                                        val zoom = event.calculateZoom()
                                        val pan = event.calculatePan()
                                        if (zoom != 1f || pan != Offset.Zero) {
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
                                            event.changes.forEach { if (it.positionChanged()) it.consume() }
                                        }
                                    }
                                } while (event.changes.any { it.pressed })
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
    val dismissDialogA11y = stringResource(R.string.a8_media_dismiss_dialog)
    Box(
        modifier = Modifier
            .fillMaxSize()
            .background(Color.Black.copy(alpha = 0.6f))
            .clickable(role = Role.Button, onClick = onDismiss)
            .semantics { contentDescription = dismissDialogA11y },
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
                            Text(
                                stringResource(R.string.a8_media_cancel),
                                style = MaterialTheme.typography.labelLarge,
                                color = colors.foreground,
                            )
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
