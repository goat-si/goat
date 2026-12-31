package si.goat.mobile.features.bots.chat

import android.Manifest
import android.net.Uri
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalContext
import androidx.core.app.ActivityCompat
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import si.goat.mobile.features.threads.attach.ComposerAttachmentAlertDialog
import si.goat.mobile.features.threads.attach.ComposerCameraRefusal
import si.goat.mobile.features.threads.attach.cameraRefusalDialog
import si.goat.mobile.features.threads.attach.findActivityOrNull
import si.goat.mobile.features.threads.attach.hasDeviceCamera
import si.goat.mobile.features.threads.attach.isCameraPermissionDeclaredInManifest
import si.goat.mobile.features.threads.attach.isCameraPermissionGranted
import si.goat.mobile.features.threads.attach.openAppSettings
import si.goat.mobile.features.threads.detail.CameraCaptureUriStore

/**
 * Take Photo for the bot composer. The app declares the camera permission, so Android refuses the camera app until the
 * person grants it. A refusal explains how to turn it on, as in the thread composer (AttachmentPickerLauncher).
 *
 * The full-resolution photo goes into a pending MediaStore row that the attachment then points to.
 */
@Composable
internal fun rememberGoatBotTakePhoto(
    onPhoto: (String, suspend () -> Uri?) -> Boolean,
    onError: (String) -> Unit,
): (String?) -> Unit {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val latestOnPhoto by rememberUpdatedState(onPhoto)
    val latestOnError by rememberUpdatedState(onError)
    var refusal by remember { mutableStateOf<ComposerCameraRefusal?>(null) }
    var pendingDraft by rememberSaveable { mutableStateOf<String?>(null) }
    var pendingUri by rememberSaveable { mutableStateOf<String?>(null) }

    val camera = rememberLauncherForActivityResult(ActivityResultContracts.TakePicture()) { saved ->
        val uri = pendingUri?.let(Uri::parse) ?: return@rememberLauncherForActivityResult
        val key = pendingDraft
        pendingUri = null
        pendingDraft = null
        val accepted = saved && key != null && latestOnPhoto(key) {
            withContext(NonCancellable + Dispatchers.IO) {
                if (CameraCaptureUriStore.finalizePendingCaptureUri(context, uri)) uri else {
                    CameraCaptureUriStore.deletePendingCaptureUri(context, uri)
                    null
                }
            }
        }
        if (!accepted) scope.launch(NonCancellable + Dispatchers.IO) {
            CameraCaptureUriStore.deletePendingCaptureUri(context, uri)
        }
    }

    fun openCamera() {
        val uri = CameraCaptureUriStore.createPendingCaptureUri(context)
            ?: return latestOnError("Camera is unavailable on this device.")
        pendingUri = uri.toString()
        runCatching { camera.launch(uri) }.onFailure { failure ->
            pendingUri = null
            CameraCaptureUriStore.deletePendingCaptureUri(context, uri)
            refusal = if (failure is SecurityException) ComposerCameraRefusal.PERMISSION_DENIED else ComposerCameraRefusal.CAMERA_UNAVAILABLE
        }
    }

    val permission = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        if (granted) return@rememberLauncherForActivityResult openCamera()
        val canAskAgain = context.findActivityOrNull()
            ?.let { ActivityCompat.shouldShowRequestPermissionRationale(it, Manifest.permission.CAMERA) } == true
        refusal = if (canAskAgain) ComposerCameraRefusal.PERMISSION_DISMISSED else ComposerCameraRefusal.PERMISSION_DENIED
    }

    refusal?.let { shown ->
        ComposerAttachmentAlertDialog(
            dialog = cameraRefusalDialog(shown),
            onDismiss = { refusal = null },
            onOpenSettings = {
                refusal = null
                openAppSettings(context)
            },
        )
    }

    return { key ->
        pendingDraft = key
        when {
            !hasDeviceCamera(context) -> refusal = ComposerCameraRefusal.CAMERA_UNAVAILABLE
            isCameraPermissionDeclaredInManifest(context) && !isCameraPermissionGranted(context) ->
                permission.launch(Manifest.permission.CAMERA)
            else -> openCamera()
        }
    }
}
