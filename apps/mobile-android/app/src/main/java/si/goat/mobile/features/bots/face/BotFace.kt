package si.goat.mobile.features.bots.face

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.awaitHorizontalTouchSlopOrCancellation
import androidx.compose.foundation.gestures.horizontalDrag
import androidx.compose.foundation.layout.size
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.drawIntoCanvas
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.nativeCanvas
import androidx.compose.ui.input.pointer.PointerInputChange
import androidx.compose.ui.input.pointer.changedToUp
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.input.pointer.positionChange
import androidx.compose.ui.layout.boundsInWindow
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.unit.Dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.currentStateAsState
import kotlin.math.abs
import si.goat.mobile.designsystem.components.rememberSystemReduceMotionEnabled

/**
 * A drawn bot face (docs/MOTION.md, docs/design/2026-12-23-bot-face-3d-prd.md). It moves while it holds the screen's one
 * motion, and is the still picture of its state otherwise. [overlay] draws over it and does not move with it.
 */
@Composable
internal fun BotFace(
    look: BotFaceLook,
    seed: String,
    state: BotFaceState,
    size: Dp,
    place: BotFacePlace,
    modifier: Modifier = Modifier,
    sinceMs: Long? = null,
    cues: BotFaceCues? = null,
    failedAtMs: Long? = null,
    overlay: DrawScope.(headInFaceUnits: android.graphics.RectF) -> Unit = {},
) {
    val still = remember(look.rig, state) { BotFaceLibrary.rest(look.rig, state) } ?: return
    val paint = remember(look, size) {
        BotFacePaint(look, size.value, checkNotNull(BotFaceLibrary.rest(look.rig, BotFaceState.IDLE)).bounds())
    }
    // Saved, so a row that scrolls away and comes back knows for which failure it has shaken its head. It also outlives a
    // time in which the face holds still because its computer is away.
    val motion = rememberSaveable(look.rig, seed, saver = BotFaceMotion.saver { BotFaceMotion(look.rig, seed) }) {
        BotFaceMotion(look.rig, seed)
    }
    if (place == BotFacePlace.STILL) {
        Canvas(modifier.size(size)) {
            drawIntoCanvas { paint.draw(it.nativeCanvas, still, this.size.width) }
            overlay(paint.bounds)
        }
        return
    }
    MovingFace(motion, still, paint, state, size, place, modifier, sinceMs, cues, failedAtMs, overlay)
}

@Composable
internal fun MovingFace(
    motion: BotFaceMotion,
    still: BotFacePicture,
    paint: BotFacePaint,
    state: BotFaceState,
    size: Dp,
    place: BotFacePlace,
    modifier: Modifier = Modifier,
    sinceMs: Long? = null,
    cues: BotFaceCues? = null,
    failedAtMs: Long? = null,
    overlay: DrawScope.(headInFaceUnits: android.graphics.RectF) -> Unit = {},
) {
    // A hidden tab, a page under another one and the background all hold their lifecycle below RESUMED.
    val lifecycle by LocalLifecycleOwner.current.lifecycle.currentStateAsState()
    val reduceMotion = rememberSystemReduceMotionEnabled()
    var isOnScreen by remember { mutableStateOf(false) }
    val canMove = isOnScreen && !reduceMotion && lifecycle.isAtLeast(Lifecycle.State.RESUMED)

    SideEffect { motion.update(BotFaceWish(state, size.value, place, sinceMs, canMove, failedAtMs)) }
    DisposableEffect(motion, cues) {
        cues?.face = motion
        onDispose { if (cues?.face === motion) cues.face = null }
    }
    DisposableEffect(motion) { onDispose { motion.leave() } }
    val turn = motion.turn
    LaunchedEffect(motion, turn) { if (turn != 0) motion.run() }

    Canvas(
        modifier
            .size(size)
            .onGloballyPositioned { isOnScreen = !it.boundsInWindow().isEmpty }
            .then(if (canMove && motion.answersTouch(size.value)) Modifier.touchFace(motion, place.takesTaps) else Modifier)
            // Its own layer, so a new picture does not redraw what is around it. The layer does not clip a jump.
            .graphicsLayer(),
    ) {
        val isLive = motion.turn != 0
        // Reading the count here, and only here, makes a new picture redraw this canvas.
        if (isLive) motion.pictures
        val picture = if (isLive || (motion.showsLastPicture && !reduceMotion)) motion.picture else still
        drawIntoCanvas { paint.draw(it.nativeCanvas, picture, this.size.width) }
        overlay(paint.bounds)
    }
}

/**
 * A sideways drag turns the head. A vertical one stays with the page, and a tap stays with the button around the face
 * unless [takesTaps] says there is none.
 */
private fun Modifier.touchFace(motion: BotFaceMotion, takesTaps: Boolean): Modifier = pointerInput(motion, takesTaps) {
    fun PointerInputChange.turnHead(by: Offset) {
        motion.dragBy(by.x / density, by.y / density, uptimeMillis - previousUptimeMillis)
        consume()
    }
    awaitEachGesture {
        val down = awaitFirstDown(requireUnconsumed = false)
        var sideways = 0f
        val start = awaitHorizontalTouchSlopOrCancellation(down.id) { change, overSlop ->
            // One event of a fast swipe can pass the slop both ways. The page scrolls then.
            val moved = change.position - down.position
            if (abs(moved.y) >= abs(moved.x)) return@awaitHorizontalTouchSlopOrCancellation
            change.consume()
            sideways = overSlop
        }
        if (start != null) {
            motion.dragStart()
            try {
                start.turnHead(Offset(sideways, 0f))
                horizontalDrag(start.id) { it.turnHead(it.positionChange()) }
            } finally {
                motion.dragEnd()
            }
        } else if (takesTaps) {
            val up = currentEvent.changes.firstOrNull { it.id == down.id } ?: return@awaitEachGesture
            val moved = (up.position - down.position).getDistance()
            if (up.changedToUp() && moved < viewConfiguration.touchSlop) {
                up.consume()
                motion.tap()
            }
        }
    }
}
