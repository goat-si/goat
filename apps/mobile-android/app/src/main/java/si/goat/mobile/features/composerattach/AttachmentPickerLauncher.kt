package si.goat.mobile.features.composerattach

import android.Manifest
import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.net.Uri
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContract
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
import si.goat.mobile.R
import si.goat.mobile.core.ComposerAttachment
import si.goat.mobile.ui.features.thread.CameraCaptureUriStore

/**
 * Stable, un-keyed visual media picker contract supporting dynamic per-launch `maxItems`.
 * Avoids tearing down and re-registering `rememberLauncherForActivityResult` inside a changing
 * `key(multiMediaCap)` when attachment count changes from 0 -> 1 -> 2 -> 3, which previously
 * caused ActivityResultRegistry re-registration races blocking a 2nd photo pick.
 */
internal data class DynamicPickVisualMediaInput(
    val request: PickVisualMediaRequest,
    val maxItems: Int,
)

internal class DynamicPickVisualMediaContract :
    ActivityResultContract<DynamicPickVisualMediaInput, List<Uri>>() {
    private var lastMaxItems: Int = 2

    override fun createIntent(context: Context, input: DynamicPickVisualMediaInput): Intent {
        lastMaxItems = input.maxItems.coerceAtLeast(1)
        return if (lastMaxItems <= 1) {
            ActivityResultContracts.PickVisualMedia().createIntent(context, input.request)
        } else {
            ActivityResultContracts.PickMultipleVisualMedia(maxItems = lastMaxItems)
                .createIntent(context, input.request)
        }
    }

    override fun parseResult(resultCode: Int, intent: Intent?): List<Uri> =
        if (lastMaxItems <= 1) {
            listOfNotNull(ActivityResultContracts.PickVisualMedia().parseResult(resultCode, intent))
        } else {
            ActivityResultContracts.PickMultipleVisualMedia(maxItems = lastMaxItems.coerceAtLeast(2))
                .parseResult(resultCode, intent)
        }
}

internal enum class AttachmentPickerFailureMode {
    /** Composer alert copy (`use-composer-attachment-actions.ts:52-130`). */
    COMPOSER,

    /** Question-card alert copy (`QuestionAttachments.tsx:172-186`). */
    QUESTION,
}

internal class AttachmentPickerController(
    val pickPhotos: () -> Unit,
    val takePhoto: () -> Unit,
    val pickFiles: () -> Unit,
    val showDialog: (ComposerAttachDialogState) -> Unit,
)

/**
 * Shared Android ActivityResult picker launchers (Photo Library, Camera with runtime permission
 * flow, and Choose Files) plus validation and RN-verbatim error/refusal dialogs.
 *
 * Used by both [ComposerAttachmentMenuButton] and [QuestionAttachments].
 */
@Composable
internal fun rememberAttachmentPickerController(
    existingCount: Int,
    totalSharedCount: Int = existingCount,
    supportsFiles: Boolean,
    maxVideoBytes: Long?,
    maxFileBytes: Long?,
    failureMode: AttachmentPickerFailureMode,
    onAttachmentsAdded: (List<ComposerAttachment>) -> Int,
    createCameraOutputUri: (Context) -> Uri? = CameraCaptureUriStore::createPendingCaptureUri,
): AttachmentPickerController {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()

    var activeDialog by remember { mutableStateOf<ComposerAttachDialogState?>(null) }
    var pendingCameraUriString by rememberSaveable { mutableStateOf<String?>(null) }

    val latestExistingCount by rememberUpdatedState(existingCount)
    val latestTotalSharedCount by rememberUpdatedState(totalSharedCount)
    val latestSupportsFiles by rememberUpdatedState(supportsFiles)
    val latestOnAttachmentsAdded by rememberUpdatedState(onAttachmentsAdded)
    val latestMaxVideoBytes by rememberUpdatedState(maxVideoBytes)
    val latestMaxFileBytes by rememberUpdatedState(maxFileBytes)
    val latestCreateCameraUri by rememberUpdatedState(createCameraOutputUri)

    fun buildFailureDialog(
        kind: ComposerAttachmentMenuActionId,
        error: ComposerAttachText?,
        rejectedCount: Int,
    ): ComposerAttachDialogState? = when (failureMode) {
        AttachmentPickerFailureMode.COMPOSER -> {
            val title = when (kind) {
                ComposerAttachmentMenuActionId.PHOTOS -> ALERT_TITLE_ATTACH_MEDIA
                ComposerAttachmentMenuActionId.CAMERA -> ALERT_TITLE_TAKE_PHOTO
                else -> ALERT_TITLE_ATTACH_FILE
            }
            attachmentFailureDialog(title, error, rejectedCount)
        }
        AttachmentPickerFailureMode.QUESTION -> questionAttachmentFailureDialog(
            isCamera = kind == ComposerAttachmentMenuActionId.CAMERA,
            error = error,
            rejectedCount = rejectedCount,
        )
    }

    fun handleMediaUris(uris: List<Uri>) {
        if (uris.isEmpty()) return
        scope.launch {
            val videoLimit = latestMaxVideoBytes
            val candidates = uris.map { uri ->
                readMediaCandidateFromUri(context = context, uri = uri, maxVideoBytes = videoLimit)
            }
            val outcome = validatePickedMediaCandidates(
                existingCount = latestExistingCount,
                maxVideoBytes = videoLimit,
                candidates = candidates,
            )
            val rejected = if (outcome.accepted.isNotEmpty()) latestOnAttachmentsAdded(outcome.accepted) else 0
            buildFailureDialog(ComposerAttachmentMenuActionId.PHOTOS, outcome.error, rejected)?.let {
                activeDialog = it
            }
        }
    }

    val visualMediaLauncher = rememberLauncherForActivityResult(
        contract = DynamicPickVisualMediaContract(),
    ) { uris ->
        if (uris.isNotEmpty()) handleMediaUris(uris)
    }

    val openDocumentsLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.OpenMultipleDocuments(),
    ) { uris ->
        if (uris.isEmpty()) return@rememberLauncherForActivityResult
        val capBytes = latestMaxFileBytes
        if (capBytes == null) {
            activeDialog = ComposerAttachDialogState(
                title = ALERT_TITLE_ATTACH_FILE,
                message = ERROR_SERVER_UNSUPPORTED_FILES,
            )
            return@rememberLauncherForActivityResult
        }
        scope.launch {
            val candidates = uris.map { uri ->
                readFileCandidateFromUri(context = context, uri = uri, maxFileBytes = capBytes)
            }
            val outcome = validatePickedFileCandidates(
                existingCount = latestExistingCount,
                maxFileBytes = capBytes,
                candidates = candidates,
            )
            val rejected = if (outcome.accepted.isNotEmpty()) latestOnAttachmentsAdded(outcome.accepted) else 0
            buildFailureDialog(ComposerAttachmentMenuActionId.FILES, outcome.error, rejected)?.let {
                activeDialog = it
            }
        }
    }

    val takePictureLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.TakePicture(),
    ) { captured ->
        val savedUriString = pendingCameraUriString ?: return@rememberLauncherForActivityResult
        val outputUri = runCatching { Uri.parse(savedUriString) }.getOrNull()
        if (outputUri == null) {
            pendingCameraUriString = null
            return@rememberLauncherForActivityResult
        }
        if (!captured) {
            pendingCameraUriString = null
            scope.launch(NonCancellable + Dispatchers.IO) {
                CameraCaptureUriStore.deletePendingCaptureUri(context, outputUri)
            }
            return@rememberLauncherForActivityResult
        }
        scope.launch {
            var published = false
            try {
                val candidate = readCapturedPhotoCandidateFromUri(context = context, uri = outputUri)
                // RN QuestionAttachments.tsx:150-153: camera counts every question's attachments.
                val outcome = validateCapturedPhotoCandidate(latestTotalSharedCount, candidate)
                if (outcome.accepted.isEmpty()) {
                    buildFailureDialog(ComposerAttachmentMenuActionId.CAMERA, outcome.error, 0)?.let {
                        activeDialog = it
                    }
                    return@launch
                }
                val finalized = withContext(NonCancellable + Dispatchers.IO) {
                    CameraCaptureUriStore.finalizePendingCaptureUri(context, outputUri)
                }
                if (!finalized) {
                    activeDialog = ComposerAttachDialogState(
                        title = ALERT_TITLE_TAKE_PHOTO,
                        message = ComposerAttachText.Res(R.string.a8_composer_err_failed_to_read, candidate.name),
                    )
                    return@launch
                }
                published = true
                val rejected = latestOnAttachmentsAdded(outcome.accepted)
                buildFailureDialog(ComposerAttachmentMenuActionId.CAMERA, outcome.error, rejected)?.let {
                    activeDialog = it
                }
            } finally {
                if (!published) {
                    withContext(NonCancellable + Dispatchers.IO) {
                        CameraCaptureUriStore.deletePendingCaptureUri(context, outputUri)
                    }
                }
                pendingCameraUriString = null
            }
        }
    }

    fun launchCameraCapture() {
        val outputUri = latestCreateCameraUri(context)
        if (outputUri == null) {
            activeDialog = ComposerAttachDialogState(
                title = ALERT_TITLE_TAKE_PHOTO,
                message = ComposerAttachText.Res(R.string.a8_composer_err_could_not_open_camera),
            )
            return
        }
        pendingCameraUriString = outputUri.toString()
        try {
            takePictureLauncher.launch(outputUri)
        } catch (_: ActivityNotFoundException) {
            pendingCameraUriString = null
            CameraCaptureUriStore.deletePendingCaptureUri(context, outputUri)
            activeDialog = cameraRefusalDialog(ComposerCameraRefusal.CAMERA_UNAVAILABLE)
        } catch (_: SecurityException) {
            pendingCameraUriString = null
            CameraCaptureUriStore.deletePendingCaptureUri(context, outputUri)
            activeDialog = cameraRefusalDialog(ComposerCameraRefusal.PERMISSION_DENIED)
        } catch (error: Throwable) {
            pendingCameraUriString = null
            CameraCaptureUriStore.deletePendingCaptureUri(context, outputUri)
            activeDialog = ComposerAttachDialogState(
                title = ALERT_TITLE_TAKE_PHOTO,
                message = error.message?.takeIf { it.isNotBlank() }?.let(ComposerAttachText::Raw)
                    ?: ComposerAttachText.Res(R.string.a8_composer_err_could_not_open_camera),
            )
        }
    }

    val cameraPermissionLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.RequestPermission(),
    ) { granted ->
        if (granted) {
            launchCameraCapture()
        } else {
            val activity = context.findActivityOrNull()
            val canAskAgain = activity != null &&
                ActivityCompat.shouldShowRequestPermissionRationale(activity, Manifest.permission.CAMERA)
            activeDialog = cameraRefusalDialog(
                if (canAskAgain) ComposerCameraRefusal.PERMISSION_DISMISSED else ComposerCameraRefusal.PERMISSION_DENIED,
            )
        }
    }

    fun pickPhotos() {
        val plan = resolveComposerMediaPickerPlan(
            existingCount = latestTotalSharedCount,
            maxVideoBytes = latestMaxVideoBytes,
            platformMaxItems = platformPickImagesMaxLimit(),
        )
        when (plan) {
            ComposerMediaPickerPlan.LimitReached -> {
                activeDialog = when (failureMode) {
                    AttachmentPickerFailureMode.COMPOSER -> ComposerAttachDialogState(
                        title = ALERT_TITLE_ATTACH_MEDIA,
                        message = maxAttachmentsError(forFiles = false),
                    )
                    AttachmentPickerFailureMode.QUESTION -> ComposerAttachDialogState(
                        title = ALERT_TITLE_ATTACH_FILE,
                        message = if (latestExistingCount >= COMPOSER_MAX_ATTACHMENTS) {
                            maxAttachmentsError(forFiles = false)
                        } else {
                            QUESTION_TOO_MANY_ATTACHMENTS_MESSAGE
                        },
                    )
                }
            }
            is ComposerMediaPickerPlan.Single -> {
                val request = PickVisualMediaRequest(
                    if (plan.includeVideo) {
                        ActivityResultContracts.PickVisualMedia.ImageAndVideo
                    } else {
                        ActivityResultContracts.PickVisualMedia.ImageOnly
                    },
                )
                runCatching {
                    visualMediaLauncher.launch(DynamicPickVisualMediaInput(request = request, maxItems = 1))
                }.onFailure { error ->
                    activeDialog = ComposerAttachDialogState(
                        title = if (failureMode == AttachmentPickerFailureMode.QUESTION) {
                            ALERT_TITLE_ATTACH_FILE
                        } else {
                            ALERT_TITLE_ATTACH_MEDIA
                        },
                        message = if (failureMode == AttachmentPickerFailureMode.QUESTION) {
                            error.message?.takeIf { it.isNotBlank() }?.let(ComposerAttachText::Raw)
                                ?: QUESTION_TRY_AGAIN_MESSAGE
                        } else {
                            ComposerAttachText.Res(R.string.a8_composer_err_could_not_open_photo_library)
                        },
                    )
                }
            }
            is ComposerMediaPickerPlan.Multiple -> {
                val request = PickVisualMediaRequest(
                    if (plan.includeVideo) {
                        ActivityResultContracts.PickVisualMedia.ImageAndVideo
                    } else {
                        ActivityResultContracts.PickVisualMedia.ImageOnly
                    },
                )
                runCatching {
                    visualMediaLauncher.launch(DynamicPickVisualMediaInput(request = request, maxItems = plan.maxItems))
                }.onFailure { error ->
                    activeDialog = ComposerAttachDialogState(
                        title = if (failureMode == AttachmentPickerFailureMode.QUESTION) {
                            ALERT_TITLE_ATTACH_FILE
                        } else {
                            ALERT_TITLE_ATTACH_MEDIA
                        },
                        message = if (failureMode == AttachmentPickerFailureMode.QUESTION) {
                            error.message?.takeIf { it.isNotBlank() }?.let(ComposerAttachText::Raw)
                                ?: QUESTION_TRY_AGAIN_MESSAGE
                        } else {
                            ComposerAttachText.Res(R.string.a8_composer_err_could_not_open_photo_library)
                        },
                    )
                }
            }
        }
    }

    fun takePhoto() {
        if (latestTotalSharedCount >= COMPOSER_MAX_ATTACHMENTS) {
            activeDialog = ComposerAttachDialogState(
                title = ALERT_TITLE_TAKE_PHOTO,
                message = maxAttachmentsError(forFiles = false),
            )
            return
        }
        if (!hasDeviceCamera(context)) {
            activeDialog = cameraRefusalDialog(ComposerCameraRefusal.CAMERA_UNAVAILABLE)
            return
        }
        if (isCameraPermissionDeclaredInManifest(context) && !isCameraPermissionGranted(context)) {
            cameraPermissionLauncher.launch(Manifest.permission.CAMERA)
        } else {
            launchCameraCapture()
        }
    }

    fun pickFiles() {
        if (!latestSupportsFiles) {
            activeDialog = ComposerAttachDialogState(
                title = ALERT_TITLE_ATTACH_FILE,
                message = ERROR_SERVER_UNSUPPORTED_FILES,
            )
            return
        }
        if (latestTotalSharedCount >= COMPOSER_MAX_ATTACHMENTS) {
            activeDialog = ComposerAttachDialogState(
                title = ALERT_TITLE_ATTACH_FILE,
                message = if (failureMode == AttachmentPickerFailureMode.QUESTION &&
                    latestExistingCount < COMPOSER_MAX_ATTACHMENTS
                ) {
                    QUESTION_TOO_MANY_ATTACHMENTS_MESSAGE
                } else {
                    maxAttachmentsError(forFiles = true)
                },
            )
            return
        }
        runCatching { openDocumentsLauncher.launch(arrayOf("*/*")) }.onFailure { error ->
            activeDialog = ComposerAttachDialogState(
                title = ALERT_TITLE_ATTACH_FILE,
                message = if (failureMode == AttachmentPickerFailureMode.QUESTION) {
                    error.message?.takeIf { it.isNotBlank() }?.let(ComposerAttachText::Raw)
                        ?: QUESTION_TRY_AGAIN_MESSAGE
                } else {
                    ComposerAttachText.Res(R.string.a8_composer_err_could_not_open_file_picker)
                },
            )
        }
    }

    activeDialog?.let { dialog ->
        ComposerAttachmentAlertDialog(
            dialog = dialog,
            onDismiss = { activeDialog = null },
            onOpenSettings = {
                activeDialog = null
                openAppSettings(context)
            },
        )
    }

    return AttachmentPickerController(
        pickPhotos = ::pickPhotos,
        takePhoto = ::takePhoto,
        pickFiles = ::pickFiles,
        showDialog = { dialog -> activeDialog = dialog },
    )
}
