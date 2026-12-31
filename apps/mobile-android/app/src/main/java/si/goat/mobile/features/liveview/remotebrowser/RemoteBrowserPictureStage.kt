package si.goat.mobile.features.liveview.remotebrowser

import android.graphics.BitmapFactory
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.calculateCentroidSize
import androidx.compose.foundation.gestures.calculatePan
import androidx.compose.foundation.gestures.calculateZoom
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.AccountCircle
import androidx.compose.material.icons.rounded.Block
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.Language
import androidx.compose.material.icons.rounded.Lock
import androidx.compose.material.icons.rounded.WarningAmber
import androidx.compose.material.icons.rounded.WifiOff
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlin.math.hypot
import kotlin.math.roundToInt
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.liveview.overlay.Wave11FText
import si.goat.mobile.features.liveview.overlay.resolve

private const val DOUBLE_TAP_MAX_INTERVAL_MS: Long = 300L
private const val DOUBLE_TAP_MAX_SLOP_PX: Float = 48f

@Composable
internal fun RemoteBrowserStage(
    state: RemoteBrowserUiState,
    viewModel: RemoteBrowserViewModel,
    onTap: (Double, Double, Double, Double) -> Unit,
    onScroll: (Double, Double, Double, Double, Double, Double, Double, Double) -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val frame = state.frame
    val hasLivePicture = frame != null && state.unavailableReason == null
    Box(
        modifier = modifier.background(if (hasLivePicture) colors.terminalCanvas else colors.screen),
        contentAlignment = Alignment.Center,
    ) {
        if (hasLivePicture) {
            // Another tab or stream starts anew, so a picture of the one before that is still being decoded does not show in it.
            key(state.selectedTabId, frame!!.stream) {
                RemoteBrowserPictureCard(
                    frame = frame,
                    surface = state.control.surface,
                    showsCursor = state.showsCursor,
                    canInteract = state.canInteract,
                    interactionKey = state.selectedTabId to state.canInteract,
                    onTap = onTap,
                    onScroll = onScroll,
                )
            }
        } else if (state.showsOpenPageForm) {
            RemoteBrowserOpenPageForm(state, viewModel)
        } else {
            RemoteBrowserCurtain(state)
        }
    }
}

/**
 * Unified single `awaitPointerEventScope` multi-touch host:
 * - `>= 2` pointers immediately lock into local pinch/pan zoom (consuming all events; zero leaked remote clicks/scrolls).
 * - View Mode (`!canInteract`): 1-finger pans when zoomed > 1x; double-tap toggles `1x <-> 2.2x`.
 * - Direct Control (`canInteract`): 1-finger tap & drag emit inverse-zoom-mapped coordinates to the host with 0ms tap delay.
 * - Floating `100%` reset button appears ONLY while `zoom.showsResetChip` (`scale > 1.01`, `PHIL-02`).
 */
@Composable
private fun RemoteBrowserPictureCard(
    frame: RemoteBrowserFrame.Image,
    surface: RemoteBrowserSurface,
    showsCursor: Boolean,
    canInteract: Boolean,
    interactionKey: Pair<String?, Boolean>,
    onTap: (Double, Double, Double, Double) -> Unit,
    onScroll: (Double, Double, Double, Double, Double, Double, Double, Double) -> Unit,
) {
    val colors = GoatTheme.colors
    var bitmap by remember { mutableStateOf<ImageBitmap?>(null) }
    val newest by rememberUpdatedState(frame)
    LaunchedEffect(Unit) {
        // Each picture is decoded to the end, then the newest one. Starting over with every frame would show none on a slow phone.
        snapshotFlow { newest }.collect { next ->
            val decoded = withContext(Dispatchers.Default) {
                runCatching { BitmapFactory.decodeByteArray(next.bytes, 0, next.bytes.size)?.asImageBitmap() }.getOrNull()
            }
            if (decoded != null) bitmap = decoded
        }
    }
    var layout by remember { mutableStateOf(IntSize.Zero) }
    var zoom by remember { mutableStateOf(RemoteBrowserViewportZoomState.IDENTITY) }
    var lastTapTimeMs by remember { mutableStateOf(0L) }
    var lastTapOffset by remember { mutableStateOf(Offset.Zero) }

    Box(
        modifier = Modifier
            .fillMaxSize()
            .clipToBounds()
            .onSizeChanged { layout = it }
            .pointerInput(layout, interactionKey) {
                awaitEachGesture {
                    val down = awaitFirstDown(requireUnconsumed = false)
                    val startPos = down.position
                    var prevPos = startPos
                    var movedBeyondSlop = false
                    var multiTouchLocked = false

                    while (true) {
                        val event = awaitPointerEvent()
                        val pressed = event.changes.filter { it.pressed }
                        if (pressed.size >= 2) {
                            multiTouchLocked = true
                            val zoomChange = event.calculateZoom()
                            val panChange = event.calculatePan()
                            if (event.calculateCentroidSize(useCurrent = false) > 0f || panChange != Offset.Zero) {
                                zoom = zoom.applying(
                                    zoomFactor = zoomChange,
                                    panX = panChange.x,
                                    panY = panChange.y,
                                    width = layout.width.toFloat(),
                                    height = layout.height.toFloat(),
                                )
                            }
                            event.changes.forEach { it.consume() }
                            continue
                        }
                        if (pressed.isEmpty()) {
                            if (!multiTouchLocked && !movedBeyondSlop) {
                                val now = down.uptimeMillis
                                if (!canInteract) {
                                    val isDoubleTap = (now - lastTapTimeMs) <= DOUBLE_TAP_MAX_INTERVAL_MS &&
                                        hypot((startPos.x - lastTapOffset.x).toDouble(), (startPos.y - lastTapOffset.y).toDouble()) <= DOUBLE_TAP_MAX_SLOP_PX
                                    if (isDoubleTap) {
                                        zoom = zoom.toggledDoubleTap(startPos.x, startPos.y, layout.width.toFloat(), layout.height.toFloat())
                                        lastTapTimeMs = 0L
                                    } else {
                                        lastTapTimeMs = now
                                        lastTapOffset = startPos
                                    }
                                } else {
                                    val (mx, my) = zoom.inversePoint(startPos.x.toDouble(), startPos.y.toDouble(), layout.width.toDouble(), layout.height.toDouble())
                                    onTap(layout.width.toDouble(), layout.height.toDouble(), mx, my)
                                }
                            }
                            break
                        }
                        if (multiTouchLocked) {
                            event.changes.forEach { it.consume() }
                            continue
                        }
                        val current = pressed.first().position
                        val dist = hypot((current.x - startPos.x).toDouble(), (current.y - startPos.y).toDouble())
                        if (dist >= REMOTE_BROWSER_TAP_SLOP_PX) movedBeyondSlop = true
                        if (movedBeyondSlop) {
                            if (!canInteract && zoom.showsResetChip) {
                                zoom = zoom.applying(
                                    zoomFactor = 1f,
                                    panX = current.x - prevPos.x,
                                    panY = current.y - prevPos.y,
                                    width = layout.width.toFloat(),
                                    height = layout.height.toFloat(),
                                )
                            } else if (canInteract && surface == RemoteBrowserSurface.BROWSER) {
                                val (sx, sy) = zoom.inversePoint(startPos.x.toDouble(), startPos.y.toDouble(), layout.width.toDouble(), layout.height.toDouble())
                                val (px, py) = zoom.inversePoint(prevPos.x.toDouble(), prevPos.y.toDouble(), layout.width.toDouble(), layout.height.toDouble())
                                val (cx, cy) = zoom.inversePoint(current.x.toDouble(), current.y.toDouble(), layout.width.toDouble(), layout.height.toDouble())
                                onScroll(layout.width.toDouble(), layout.height.toDouble(), sx, sy, px, py, cx, cy)
                            }
                            pressed.first().consume()
                        }
                        prevPos = current
                    }
                }
            },
    ) {
        Box(
            modifier = Modifier
                .fillMaxSize()
                .graphicsLayer {
                    scaleX = zoom.scale
                    scaleY = zoom.scale
                    translationX = zoom.offsetX
                    translationY = zoom.offsetY
                },
        ) {
            val currentBitmap = bitmap
            if (currentBitmap != null) {
                Image(currentBitmap, null, contentScale = ContentScale.Fit, modifier = Modifier.fillMaxSize())
                val onPictureShown = LocalPictureShown.current
                val hasRoom = layout.width > 0 && layout.height > 0
                LaunchedEffect(currentBitmap, hasRoom) { if (hasRoom) onPictureShown() }
            }
            val cursor = frame.cursor
            if (showsCursor && cursor != null && layout.width > 0 && layout.height > 0) {
                val fitted = containFit(
                    layout.width.toDouble(),
                    layout.height.toDouble(),
                    frame.width.toDouble().takeIf { frame.width > 0 },
                    frame.height.toDouble().takeIf { frame.height > 0 },
                )
                if (fitted != null) {
                    val x = fitted.left + cursor.fx.coerceIn(0.0, 1.0) * fitted.width
                    val y = fitted.top + cursor.fy.coerceIn(0.0, 1.0) * fitted.height
                    val agentCursorLabel = stringResource(R.string.w11f_remote_agent_cursor)
                    Box(
                        modifier = Modifier
                            .offset { IntOffset(x.roundToInt(), y.roundToInt()) }
                            .size(12.dp)
                            .clip(CircleShape)
                            .background(colors.primary)
                            .border(1.5.dp, colors.onPrimary, CircleShape)
                            .semantics { contentDescription = agentCursorLabel },
                    )
                }
            }
        }

        if (zoom.showsResetChip) {
            val resetLabel = stringResource(R.string.secondary_ux_reset_zoom, 100)
            Surface(
                onClick = { zoom = RemoteBrowserViewportZoomState.IDENTITY },
                shape = RoundedCornerShape(10.dp),
                color = colors.card,
                border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                modifier = Modifier
                    .align(Alignment.BottomEnd)
                    .padding(12.dp)
                    .defaultMinSize(minWidth = GoatTokens.MinTouchTarget, minHeight = GoatTokens.MinTouchTarget)
                    .semantics { contentDescription = resetLabel }
                    .testTag("remote-browser-reset-zoom"),
            ) {
                Box(contentAlignment = Alignment.Center, modifier = Modifier.padding(horizontal = 12.dp)) {
                    Text(
                        text = zoom.zoomPercentLabel,
                        fontSize = 12.sp,
                        lineHeight = 16.sp,
                        fontWeight = FontWeight.SemiBold,
                        color = colors.foreground,
                    )
                }
            }
        }
    }
}

@Composable
private fun RemoteBrowserCurtain(state: RemoteBrowserUiState) {
    val colors = GoatTheme.colors
    val isDesktop = state.control.surface == RemoteBrowserSurface.DESKTOP
    val message = when (state.unavailableReason) {
        "windowGone" -> Wave11FText.Res(if (isDesktop) R.string.b26_live_no_window else R.string.b26_live_no_tabs)
        else -> state.unavailableMessage
    }
    if (message == null) {
        val loadingLabel = stringResource(R.string.w11f_remote_loading)
        CircularProgressIndicator(
            color = colors.foregroundMuted,
            strokeWidth = 2.dp,
            modifier = Modifier.size(24.dp).semantics { contentDescription = loadingLabel },
        )
        return
    }
    Column(
        modifier = Modifier.padding(horizontal = 24.dp).widthIn(max = 320.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Icon(
            imageVector = unavailableIcon(state.unavailableReason),
            contentDescription = null,
            tint = colors.foregroundMuted,
            modifier = Modifier.size(26.dp),
        )
        Text(message.resolve(), fontSize = 15.sp, lineHeight = 20.sp, color = colors.foregroundMuted, textAlign = TextAlign.Center)
        if (isDesktop && state.unavailableReason == "windowGone") {
            Text(
                text = stringResource(R.string.b26_live_no_window_detail),
                fontSize = 13.sp,
                lineHeight = 18.sp,
                color = colors.foregroundMuted,
                textAlign = TextAlign.Center,
            )
        }
        if (isDesktop && state.unavailableReason == "stopped") {
            Text(
                text = REMOTE_BROWSER_RESUME_ON_DESKTOP.resolve(),
                fontSize = 13.sp,
                lineHeight = 18.sp,
                color = colors.foregroundMuted,
                textAlign = TextAlign.Center,
            )
        }
    }
}

private fun unavailableIcon(reason: String?): ImageVector = when (reason) {
    REMOTE_BROWSER_PRIVACY_REASON,
    "screenRecordingNotGranted", "appNotApproved", "permission_denied", "not_authorized",
    "live_access_off", "live_access_view_only", "live_access_revoked",
    -> Icons.Rounded.Lock
    "paused", "person_in_control" -> Icons.Rounded.AccountCircle
    "stopped", "host_unsupported", "unsupported", "remote_unsupported" -> Icons.Rounded.Block
    REMOTE_BROWSER_FINISHED_REASON -> Icons.Rounded.Check
    "windowGone", "windowUnknown" -> Icons.Rounded.Language
    "disconnected" -> Icons.Rounded.WifiOff
    else -> Icons.Rounded.WarningAmber
}
