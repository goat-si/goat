package si.goat.mobile.features.pairing.flow

import android.annotation.SuppressLint
import android.graphics.SurfaceTexture
import android.view.TextureView
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.viewinterop.AndroidView
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import si.goat.mobile.designsystem.l10n.appCopy

/**
 * Embeddable Camera2 + YUV `ImageReader` QR scanner viewfinder mounted inside [PairingScanCard].
 *
 * Mirrors RN `CameraView` inside `PairingScanCard.tsx`:
 * - No full-screen chrome and no own permission prompt (the hosting page requests permission first).
 * - Releases the camera immediately whenever [active] becomes `false`, the host lifecycle pauses
 *   (`ON_PAUSE` / `ON_STOP`), the `TextureView` surface is destroyed, or the composable disposes.
 * - Supports live flashlight toggling via `CaptureRequest.FLASH_MODE_TORCH` without reopening the
 *   camera session.
 */
@Composable
fun LiveQRScannerView(
    active: Boolean,
    frameDecoder: QrFrameDecoder,
    torchOn: Boolean,
    onDecoded: (String) -> Unit,
    onUnavailable: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val tr = appCopy()
    val lifecycleOwner = LocalLifecycleOwner.current
    var isResumed by remember(lifecycleOwner) {
        mutableStateOf(lifecycleOwner.lifecycle.currentState.isAtLeast(Lifecycle.State.RESUMED))
    }

    DisposableEffect(lifecycleOwner) {
        val observer = LifecycleEventObserver { _, event ->
            when (event) {
                Lifecycle.Event.ON_RESUME -> isResumed = true
                Lifecycle.Event.ON_PAUSE, Lifecycle.Event.ON_STOP -> isResumed = false
                else -> Unit
            }
        }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose {
            isResumed = false
            lifecycleOwner.lifecycle.removeObserver(observer)
        }
    }

    val effectiveActive = active && isResumed

    Camera2PreviewHost(
        isActive = effectiveActive,
        frameDecoder = frameDecoder,
        torchOn = torchOn,
        onFrameDecoded = onDecoded,
        onUnavailable = onUnavailable,
        modifier = modifier.semantics {
            if (effectiveActive) {
                contentDescription = tr("QR code scanner active. Point camera at GOAT Desktop.")
            }
        },
    )
}

@SuppressLint("MissingPermission")
@Composable
private fun Camera2PreviewHost(
    isActive: Boolean,
    frameDecoder: QrFrameDecoder,
    torchOn: Boolean,
    onFrameDecoded: (String) -> Unit,
    onUnavailable: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val context = LocalContext.current
    val currentDecoder by rememberUpdatedState(frameDecoder)
    val currentTorchOn by rememberUpdatedState(torchOn)
    val currentOnFrameDecoded by rememberUpdatedState(onFrameDecoded)
    val currentOnUnavailable by rememberUpdatedState(onUnavailable)
    val currentIsActive by rememberUpdatedState(isActive)
    val stateHolder = remember { Camera2PreviewSessionHolder() }
    var availableTexture by remember { mutableStateOf<SurfaceTexture?>(null) }

    DisposableEffect(isActive, availableTexture, context) {
        val texture = availableTexture
        if (isActive && texture != null) {
            val started = stateHolder.openRearCamera(
                context = context,
                surfaceTexture = texture,
                frameDecoder = QrFrameDecoder { frame -> currentDecoder.decode(frame) },
                torchOn = currentTorchOn,
                onFrameDecoded = { decoded ->
                    if (currentIsActive) {
                        currentOnFrameDecoded(decoded)
                    }
                },
                onUnavailable = { currentOnUnavailable() },
            )
            if (!started) currentOnUnavailable()
        } else {
            stateHolder.close()
        }
        onDispose { stateHolder.close() }
    }

    LaunchedEffect(torchOn, isActive) {
        if (isActive) {
            stateHolder.setTorchEnabled(torchOn)
        }
    }

    AndroidView(
        factory = { ctx ->
            TextureView(ctx).apply {
                surfaceTextureListener = object : TextureView.SurfaceTextureListener {
                    override fun onSurfaceTextureAvailable(surface: SurfaceTexture, width: Int, height: Int) {
                        availableTexture = surface
                    }

                    override fun onSurfaceTextureSizeChanged(surface: SurfaceTexture, width: Int, height: Int) = Unit

                    override fun onSurfaceTextureDestroyed(surface: SurfaceTexture): Boolean {
                        availableTexture = null
                        stateHolder.close()
                        return true
                    }

                    override fun onSurfaceTextureUpdated(surface: SurfaceTexture) = Unit
                }
                if (isAvailable && surfaceTexture != null) {
                    availableTexture = surfaceTexture
                }
            }
        },
        modifier = modifier,
    )
}
