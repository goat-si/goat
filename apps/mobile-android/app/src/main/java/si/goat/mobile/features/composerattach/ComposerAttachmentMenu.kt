package si.goat.mobile.features.composerattach

import android.Manifest
import android.content.ActivityNotFoundException
import android.content.Context
import android.net.Uri
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Box
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.core.app.ActivityCompat
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import si.goat.mobile.core.ComposerAttachHostCalls
import si.goat.mobile.core.ComposerAttachment
import si.goat.mobile.core.ComposerFileAttachmentCapability
import si.goat.mobile.core.CoreValueResult
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.ThreadPersistenceState
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.ui.features.thread.CameraCaptureUriStore

/**
 * Composer `+` attachment button anchored to RN's exact Android dropdown menu
 * (`apps/mobile/src/features/threads/ComposerAttachmentButton.tsx` and
 * `apps/mobile/src/state/use-composer-attachment-actions.ts`).
 */
@Composable
fun ComposerAttachmentMenuButton(
    threadId: String,
    environmentId: String,
    coreClient: GoatCoreClient,
    existingAttachmentCount: Int,
    onAttachmentsAdded: (List<ComposerAttachment>) -> Int,
    modifier: Modifier = Modifier,
    disabled: Boolean = false,
    isDraft: Boolean = false,
    hostCalls: ComposerAttachHostCalls = coreClient,
    createCameraOutputUri: (Context) -> Uri? = CameraCaptureUriStore::createPendingCaptureUri,
) {
    val context = LocalContext.current
    val navigator = LocalGoatNavigator.current
    val scope = rememberCoroutineScope()

    var menuExpanded by remember { mutableStateOf(false) }
    var activeDialog by remember { mutableStateOf<ComposerAttachDialogState?>(null) }
    var pendingCameraUriString by rememberSaveable { mutableStateOf<String?>(null) }
    var fileCapability by remember(hostCalls, environmentId) {
        mutableStateOf<ComposerFileAttachmentCapability?>(null)
    }
    var persistenceState by remember(hostCalls, threadId) {
        mutableStateOf<ThreadPersistenceState?>(null)
    }

    LaunchedEffect(hostCalls, environmentId, threadId) {
        fileCapability = when (val cap = hostCalls.getComposerFileAttachmentCapability(environmentId)) {
            is CoreValueResult.Success -> cap.value
            is CoreValueResult.Failure -> null
        }
        persistenceState = when (val persist = hostCalls.getThreadPersistenceState(threadId)) {
            is CoreValueResult.Success -> persist.value
            is CoreValueResult.Failure -> null
        }
    }

    val supportsFiles = fileCapability?.supported == true
    val maxVideoBytes: Long? = fileCapability
        ?.takeIf { it.supported && it.attachmentUploadsEnabled }
        ?.maxUploadBytes
    val maxFileBytes: Long? = fileCapability
        ?.takeIf { it.supported }
        ?.maxUploadBytes
    val canOpenMediaStudio = environmentId.isNotBlank() && navigator.canOpen(GoatRouteName.MediaStudio)

    val menuItems = remember(supportsFiles, isDraft, canOpenMediaStudio, persistenceState) {
        buildComposerAttachmentMenuItems(
            ComposerAttachmentMenuConfig(
                supportsFiles = supportsFiles,
                isDraft = isDraft,
                canOpenMediaStudio = canOpenMediaStudio,
                persistence = persistenceState,
            ),
        )
    }

    val latestExistingCount by rememberUpdatedState(existingAttachmentCount)
    val latestOnAttachmentsAdded by rememberUpdatedState(onAttachmentsAdded)
    val latestMaxVideoBytes by rememberUpdatedState(maxVideoBytes)
    val latestMaxFileBytes by rememberUpdatedState(maxFileBytes)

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
            attachmentFailureDialog(ALERT_TITLE_ATTACH_MEDIA, outcome.error, rejected)?.let {
                activeDialog = it
            }
        }
    }

    val singleMediaLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.PickVisualMedia(),
    ) { uri ->
        if (uri != null) handleMediaUris(listOf(uri))
    }

    val multiMediaCap = (COMPOSER_MAX_ATTACHMENTS - existingAttachmentCount)
        .coerceIn(2, platformPickImagesMaxLimit())
    val multiMediaLauncher = key(multiMediaCap) {
        rememberLauncherForActivityResult(
            contract = ActivityResultContracts.PickMultipleVisualMedia(maxItems = multiMediaCap),
        ) { uris ->
            if (uris.isNotEmpty()) handleMediaUris(uris)
        }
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
            attachmentFailureDialog(ALERT_TITLE_ATTACH_FILE, outcome.error, rejected)?.let {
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
                val outcome = validateCapturedPhotoCandidate(latestExistingCount, candidate)
                if (outcome.accepted.isEmpty()) {
                    attachmentFailureDialog(ALERT_TITLE_TAKE_PHOTO, outcome.error, 0)?.let {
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
                        message = "Failed to read '${candidate.name}'.",
                    )
                    return@launch
                }
                published = true
                val rejected = latestOnAttachmentsAdded(outcome.accepted)
                attachmentFailureDialog(ALERT_TITLE_TAKE_PHOTO, outcome.error, rejected)?.let {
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
        val outputUri = createCameraOutputUri(context)
        if (outputUri == null) {
            activeDialog = ComposerAttachDialogState(
                title = ALERT_TITLE_TAKE_PHOTO,
                message = "Could not open the camera.",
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
                message = error.message?.takeIf { it.isNotBlank() } ?: "Could not open the camera.",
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

    fun onSelectAction(actionId: ComposerAttachmentMenuActionId) {
        menuExpanded = false
        when (actionId) {
            ComposerAttachmentMenuActionId.PHOTOS -> {
                val plan = resolveComposerMediaPickerPlan(
                    existingCount = existingAttachmentCount,
                    maxVideoBytes = maxVideoBytes,
                    platformMaxItems = platformPickImagesMaxLimit(),
                )
                when (plan) {
                    ComposerMediaPickerPlan.LimitReached -> {
                        activeDialog = ComposerAttachDialogState(
                            title = ALERT_TITLE_ATTACH_MEDIA,
                            message = maxAttachmentsError(forFiles = false),
                        )
                    }
                    is ComposerMediaPickerPlan.Single -> {
                        val request = PickVisualMediaRequest(
                            if (plan.includeVideo) {
                                ActivityResultContracts.PickVisualMedia.ImageAndVideo
                            } else {
                                ActivityResultContracts.PickVisualMedia.ImageOnly
                            },
                        )
                        runCatching { singleMediaLauncher.launch(request) }.onFailure {
                            activeDialog = ComposerAttachDialogState(
                                title = ALERT_TITLE_ATTACH_MEDIA,
                                message = "Could not open the photo library.",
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
                        runCatching { multiMediaLauncher.launch(request) }.onFailure {
                            activeDialog = ComposerAttachDialogState(
                                title = ALERT_TITLE_ATTACH_MEDIA,
                                message = "Could not open the photo library.",
                            )
                        }
                    }
                }
            }
            ComposerAttachmentMenuActionId.CAMERA -> {
                if (existingAttachmentCount >= COMPOSER_MAX_ATTACHMENTS) {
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
            ComposerAttachmentMenuActionId.FILES -> {
                if (!supportsFiles) {
                    activeDialog = ComposerAttachDialogState(
                        title = ALERT_TITLE_ATTACH_FILE,
                        message = ERROR_SERVER_UNSUPPORTED_FILES,
                    )
                    return
                }
                if (existingAttachmentCount >= COMPOSER_MAX_ATTACHMENTS) {
                    activeDialog = ComposerAttachDialogState(
                        title = ALERT_TITLE_ATTACH_FILE,
                        message = maxAttachmentsError(forFiles = true),
                    )
                    return
                }
                runCatching { openDocumentsLauncher.launch(arrayOf("*/*")) }.onFailure {
                    activeDialog = ComposerAttachDialogState(
                        title = ALERT_TITLE_ATTACH_FILE,
                        message = "Could not open the file picker.",
                    )
                }
            }
            ComposerAttachmentMenuActionId.MEDIA_STUDIO -> {
                if (!isDraft && canOpenMediaStudio) {
                    navigator.navigate(GoatRoute.MediaStudio(environmentId))
                }
            }
            ComposerAttachmentMenuActionId.PERSISTENCE -> {
                val current = persistenceState ?: return
                if (!current.supported || current.disabled) return
                val nextEnabled = !current.enabled
                scope.launch {
                    when (val result = hostCalls.setThreadPersistenceEnabled(threadId, nextEnabled)) {
                        is CoreValueResult.Success -> persistenceState = result.value
                        // The host refused: say so instead of leaving the toggle silently unchanged.
                        is CoreValueResult.Failure -> activeDialog = ComposerAttachDialogState(
                            title = "Persistence mode",
                            message = result.message,
                        )
                    }
                }
            }
        }
    }

    Box(modifier = modifier) {
        ComposerPlusButton(
            enabled = !disabled,
            onClick = { menuExpanded = true },
        )
        ComposerAttachmentDropdownMenu(
            expanded = menuExpanded,
            items = menuItems,
            onDismissRequest = { menuExpanded = false },
            onSelectAction = ::onSelectAction,
        )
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
}
