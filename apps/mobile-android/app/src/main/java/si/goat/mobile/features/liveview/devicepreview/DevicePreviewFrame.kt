package si.goat.mobile.features.liveview.devicepreview

import android.graphics.BitmapFactory
import androidx.compose.foundation.Image
import androidx.compose.foundation.focusable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.requiredSize
import androidx.compose.foundation.layout.size
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.withContext
import si.goat.mobile.features.media.studio.defaultMediaDecodeDispatcher

internal const val DEVICE_PREVIEW_FRAME_TAG: String = "device_preview_stream_frame"

@Composable
internal fun DeviceFrame(
    state: DevicePreviewUiState,
    label: String,
    physical: Boolean,
    viewModel: DevicePreviewViewModel,
) {
    val bytes = state.frame
    var image by remember { mutableStateOf<ImageBitmap?>(null) }
    val focusRequester = remember { FocusRequester() }
    val acceptsHubKeyboard = state.canControl && !physical
    LaunchedEffect(acceptsHubKeyboard, state.controlsVisible) {
        if (acceptsHubKeyboard) {
            runCatching { focusRequester.requestFocus() }
        }
    }
    LaunchedEffect(bytes) {
        if (bytes == null) {
            image = null
        } else {
            val decoded = withContext(defaultMediaDecodeDispatcher()) {
                runCatching { BitmapFactory.decodeByteArray(bytes, 0, bytes.size)?.asImageBitmap() }.getOrNull()
            }
            if (decoded != null) image = decoded
        }
    }
    BoxWithConstraints(modifier = Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
        val frameModifier = if (physical || !maxWidth.value.isFinite() || !maxHeight.value.isFinite()) {
            Modifier.fillMaxSize()
        } else {
            val fitted = fittedFrameSize(maxWidth, maxHeight, hubFrameAspect(state))
            Modifier.size(fitted.first, fitted.second)
        }
        Box(
            modifier = frameModifier
                .clipToBounds()
                .testTag(DEVICE_PREVIEW_FRAME_TAG)
                .focusRequester(focusRequester)
                .focusable(enabled = acceptsHubKeyboard)
                .then(if (image == null) Modifier.semantics { contentDescription = label } else Modifier)
                .devicePointerInput(
                    canControl = state.canControl,
                    physical = physical,
                    selectedKey = state.selectedKey,
                    onRequestFocus = { if (acceptsHubKeyboard) runCatching { focusRequester.requestFocus() } },
                    viewModel = viewModel,
                )
                .deviceKeyboardInput(canControl = state.canControl, physical = physical, viewModel = viewModel),
            contentAlignment = Alignment.Center,
        ) {
            val currentImage = image
            if (currentImage != null) {
                val degrees = streamRotationDegrees(state, physical)
                BoxWithConstraints(modifier = Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                    val sideways = degrees == 90f || degrees == -90f
                    Image(
                        bitmap = currentImage,
                        contentDescription = label,
                        contentScale = if (physical) ContentScale.Fit else ContentScale.FillBounds,
                        modifier = (
                            if (sideways) Modifier.requiredSize(width = maxHeight, height = maxWidth) else Modifier.fillMaxSize()
                        ).graphicsLayer { rotationZ = degrees },
                    )
                }
            }
        }
    }
}

private fun Modifier.devicePointerInput(
    canControl: Boolean,
    physical: Boolean,
    selectedKey: DevicePreviewKey?,
    onRequestFocus: () -> Unit,
    viewModel: DevicePreviewViewModel,
): Modifier = pointerInput(canControl, physical, selectedKey) {
    if (!canControl) return@pointerInput
    if (physical) {
        detectTapGestures { offset ->
            viewModel.tapPhysical(size.width.toDouble(), size.height.toDouble(), offset.x.toDouble(), offset.y.toDouble())
        }
    } else {
        awaitEachGesture {
            val down = awaitFirstDown()
            onRequestFocus()
            val touchKey = selectedKey
            val width = size.width.toDouble()
            val height = size.height.toDouble()
            var ended = false
            fun send(phase: DeviceTouchPhase, x: Float, y: Float) {
                viewModel.touch(phase, 0.0, 0.0, width, height, x.toDouble(), y.toDouble())
            }
            send(DeviceTouchPhase.BEGIN, down.position.x, down.position.y)
            try {
                while (true) {
                    val event = awaitPointerEvent()
                    val change = event.changes.firstOrNull { it.id == down.id } ?: break
                    if (!change.pressed) {
                        ended = true
                        send(DeviceTouchPhase.END, change.position.x, change.position.y)
                        break
                    }
                    send(DeviceTouchPhase.MOVE, change.position.x, change.position.y)
                }
            } finally {
                if (!ended) viewModel.cancelTouch(touchKey)
            }
        }
    }
}

private fun Modifier.deviceKeyboardInput(
    canControl: Boolean,
    physical: Boolean,
    viewModel: DevicePreviewViewModel,
): Modifier = onPreviewKeyEvent { keyEvent ->
    if (!canControl || physical) return@onPreviewKeyEvent false
    val isDown = when (keyEvent.type) {
        KeyEventType.KeyDown -> true
        KeyEventType.KeyUp -> false
        else -> return@onPreviewKeyEvent false
    }
    val native = keyEvent.nativeKeyEvent
    val domKey = DevicePreviewLiveInput.domKeyFromAndroidKeyEvent(native.keyCode, native.unicodeChar)
        ?: return@onPreviewKeyEvent false
    viewModel.pressKey(domKey, isDown = isDown)
}

private fun hubFrameAspect(state: DevicePreviewUiState): Float {
    val width = state.screenWidth
    val height = state.screenHeight
    if (width <= 0 || height <= 0) return 9f / 19.5f
    val landscape = state.orientation == DeviceOrientation.LANDSCAPE_LEFT ||
        state.orientation == DeviceOrientation.LANDSCAPE_RIGHT
    val longSide = maxOf(width, height).toFloat()
    val shortSide = minOf(width, height).toFloat()
    if (shortSide <= 0f) return 9f / 19.5f
    return if (landscape) longSide / shortSide else shortSide / longSide
}

private fun fittedFrameSize(maxWidth: Dp, maxHeight: Dp, aspect: Float): Pair<Dp, Dp> {
    if (maxWidth <= 0.dp || maxHeight <= 0.dp || aspect <= 0f) return maxWidth to maxHeight
    val boxAspect = maxWidth.value / maxHeight.value
    return if (boxAspect > aspect) (maxHeight * aspect) to maxHeight else maxWidth to (maxWidth / aspect)
}

private fun streamRotationDegrees(state: DevicePreviewUiState, physical: Boolean): Float {
    if (physical) return 0f
    val portraitFramebuffer = state.screenWidth > 0 && state.screenHeight > 0 && state.screenWidth <= state.screenHeight
    if (!portraitFramebuffer || state.selected?.kind != DevicePreviewKind.IOS_SIMULATOR) return 0f
    return when (state.orientation) {
        DeviceOrientation.LANDSCAPE_LEFT -> 90f
        DeviceOrientation.LANDSCAPE_RIGHT -> -90f
        DeviceOrientation.PORTRAIT_UPSIDE_DOWN -> 180f
        DeviceOrientation.PORTRAIT -> 0f
    }
}
