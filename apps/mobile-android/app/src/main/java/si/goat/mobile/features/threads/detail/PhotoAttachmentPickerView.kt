package si.goat.mobile.features.threads.detail

import android.content.Context
import android.net.Uri
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.Image
import androidx.compose.material.icons.outlined.PhotoCamera
import androidx.compose.material.icons.outlined.PhotoLibrary
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.util.UUID
import si.goat.mobile.designsystem.components.GoatFeedbackBanner
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.threads.attach.DynamicPickVisualMediaContract
import si.goat.mobile.features.threads.attach.DynamicPickVisualMediaInput

/** Resolves the Android Photo Picker visual media filter for [PhotoAttachmentPickerSheet]. */
internal fun resolveVisualMediaPickerType(
    allowVideo: Boolean,
): ActivityResultContracts.PickVisualMedia.VisualMediaType =
    if (allowVideo) {
        ActivityResultContracts.PickVisualMedia.ImageAndVideo
    } else {
        ActivityResultContracts.PickVisualMedia.ImageOnly
    }

/**
 * Native Android Photo Picker (`PickVisualMedia` / `PickMultipleVisualMedia`) + full-resolution
 * Camera Capture (`TakePicture` with saved owned `content://` URI) bottom sheet (`ModalBottomSheet`)
 * adhering to Recessed Precision (`DESIGN.md §1.3, §10.2`).
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun PhotoAttachmentPickerSheet(
    draftState: PhotoAttachmentDraftState,
    onAttachmentsPicked: (List<DraftPhotoAttachment>) -> Unit,
    onDismiss: () -> Unit,
    modifier: Modifier = Modifier,
    onAttachmentsRejected: ((List<AttachmentRejection>) -> Unit)? = null,
    onRequestCameraCapture: (() -> Unit)? = null,
    allowVideo: Boolean = false,
    createCameraOutputUri: (Context) -> Uri? = CameraCaptureUriStore::createPendingCaptureUri,
) {
    val context = LocalContext.current
    val colors = GoatTheme.colors
    val scope = rememberCoroutineScope()
    var localError by remember { mutableStateOf<String?>(null) }
    var isProcessing by remember { mutableStateOf(false) }
    // Persisted via rememberSaveable so Activity recreation while the Camera app is open
    // never loses the pending capture URI or skips MediaStore cleanup.
    var pendingCameraUriString by rememberSaveable { mutableStateOf<String?>(null) }

    fun deliverValidatedCandidates(candidates: List<DraftPhotoAttachment>): AttachmentAddResult? {
        if (candidates.isEmpty()) {
            localError = "Unable to decode the selected image."
            return null
        }
        val result = draftState.addAll(candidates)
        val decision = resolvePickerDeliveryDecision(
            result = result,
            hasExternalRejectionSink = onAttachmentsRejected != null,
        )
        if (decision.rejections.isNotEmpty()) onAttachmentsRejected?.invoke(decision.rejections)
        if (decision.added.isNotEmpty()) onAttachmentsPicked(decision.added)
        localError = decision.inlineFeedback
        if (decision.shouldDismiss) onDismiss()
        return result
    }

    fun ingestUris(uris: List<Uri>) {
        if (uris.isEmpty()) return
        scope.launch {
            isProcessing = true
            localError = null
            try {
                val candidates = uris.map { uri ->
                    ImageScalingHelper.buildDraftAttachmentFromUri(
                        context = context,
                        uri = uri,
                        maxFileBytes = draftState.maxFileBytes,
                    ) ?: DraftPhotoAttachment(
                        id = "unreadable-${UUID.randomUUID()}",
                        displayName = "photo.jpg",
                        uriString = uri.toString(),
                        mimeType = "image/jpeg",
                        sizeBytes = 0L,
                    )
                }
                deliverValidatedCandidates(candidates)
            } finally {
                isProcessing = false
            }
        }
    }

    val photoPickerLauncher = rememberLauncherForActivityResult(
        contract = DynamicPickVisualMediaContract,
    ) { uris ->
        if (uris.isNotEmpty()) ingestUris(uris)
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
            CameraCaptureUriStore.deletePendingCaptureUri(context, outputUri)
            return@rememberLauncherForActivityResult
        }
        scope.launch {
            isProcessing = true
            localError = null
            var published = false
            try {
                // Measure and validate the pending capture BEFORE publishing IS_PENDING = 0 into MediaStore.
                val attachment = ImageScalingHelper.buildDraftAttachmentFromUri(
                    context = context,
                    uri = outputUri,
                    maxFileBytes = draftState.maxFileBytes,
                )
                if (attachment == null) {
                    localError = "Unable to read the captured photo."
                } else if (draftState.add(attachment).added.isEmpty()) {
                    deliverValidatedCandidates(listOf(attachment))
                } else {
                    val finalized = withContext(NonCancellable + Dispatchers.IO) {
                        CameraCaptureUriStore.finalizePendingCaptureUri(context, outputUri)
                    }
                    if (!finalized) {
                        localError = "Unable to save the captured photo."
                    } else {
                        published = true
                        deliverValidatedCandidates(listOf(attachment))
                    }
                }
            } finally {
                if (!published) {
                    withContext(NonCancellable + Dispatchers.IO) {
                        CameraCaptureUriStore.deletePendingCaptureUri(context, outputUri)
                    }
                }
                isProcessing = false
                pendingCameraUriString = null
            }
        }
    }

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        containerColor = colors.card,
        shape = RoundedCornerShape(topStart = GoatTokens.SheetRadius, topEnd = GoatTokens.SheetRadius),
        modifier = modifier,
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp)
                .padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text(
                    text = "Add photo",
                    style = MaterialTheme.typography.titleLarge,
                    color = colors.foreground,
                    modifier = Modifier.semantics { heading() },
                )
                // PHIL-02: silent at 0 attached; show tabular capacity counter once attachments exist.
                if (draftState.items.isNotEmpty()) {
                    Text(
                        text = "${draftState.items.size} / ${draftState.maxCount}",
                        style = GoatTokens.TabularNumericStyle,
                        color = colors.foregroundMuted,
                    )
                }
            }

            if (localError != null) {
                GoatFeedbackBanner(
                    message = localError!!,
                    isDanger = true,
                    onDismiss = { localError = null },
                )
            }

            val launchMode = resolvePhotoPickerLaunchMode(draftState.remainingSlots)
            val canAttachMore = launchMode != PhotoPickerLaunchMode.Disabled && !isProcessing

            PhotoPickerActionRow(
                icon = Icons.Outlined.PhotoLibrary,
                title = "Photo library",
                subtitle = when (launchMode) {
                    PhotoPickerLaunchMode.Disabled -> "Attachment limit reached (${draftState.maxCount} max)"
                    PhotoPickerLaunchMode.Single -> "Choose 1 remaining photo"
                    is PhotoPickerLaunchMode.Multiple -> "Choose up to ${launchMode.maxItems} photos"
                },
                enabled = canAttachMore,
                onClick = {
                    val request = PickVisualMediaRequest(resolveVisualMediaPickerType(allowVideo))
                    runCatching {
                        when (launchMode) {
                            PhotoPickerLaunchMode.Disabled -> Unit
                            PhotoPickerLaunchMode.Single -> photoPickerLauncher.launch(
                                DynamicPickVisualMediaInput(request = request, maxItems = 1),
                            )
                            is PhotoPickerLaunchMode.Multiple -> photoPickerLauncher.launch(
                                DynamicPickVisualMediaInput(request = request, maxItems = launchMode.maxItems),
                            )
                        }
                    }.onFailure {
                        localError = "Photo library picker is unavailable on this device."
                    }
                },
            )

            PhotoPickerActionRow(
                icon = Icons.Outlined.PhotoCamera,
                title = "Take photo",
                subtitle = if (canAttachMore) {
                    "Capture a full-resolution photo with the camera"
                } else {
                    "Remove an attachment before capturing another photo"
                },
                enabled = canAttachMore,
                onClick = {
                    if (onRequestCameraCapture != null) {
                        onRequestCameraCapture()
                    } else {
                        val outputUri = createCameraOutputUri(context)
                        if (outputUri == null) {
                            localError = "Camera capture output is unavailable on this device."
                            return@PhotoPickerActionRow
                        }
                        pendingCameraUriString = outputUri.toString()
                        runCatching { takePictureLauncher.launch(outputUri) }.onFailure {
                            pendingCameraUriString = null
                            CameraCaptureUriStore.deletePendingCaptureUri(context, outputUri)
                            localError = "No camera app is available on this device."
                        }
                    }
                },
            )
        }
    }
}

@Composable
private fun PhotoPickerActionRow(
    icon: ImageVector,
    title: String,
    subtitle: String,
    enabled: Boolean,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    Surface(
        onClick = onClick,
        enabled = enabled,
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.groupedCard,
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.MinTouchTarget),
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 14.dp, vertical = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Icon(
                imageVector = icon,
                contentDescription = null,
                tint = if (enabled) colors.foreground else colors.foregroundTertiary,
                modifier = Modifier.size(22.dp),
            )
            Column(modifier = Modifier.weight(1f)) {
                Text(
                    text = title,
                    style = MaterialTheme.typography.titleMedium,
                    color = if (enabled) colors.foreground else colors.foregroundTertiary,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                Text(
                    text = subtitle,
                    style = MaterialTheme.typography.bodySmall,
                    color = if (enabled) colors.foregroundMuted else colors.foregroundTertiary,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
    }
}

/**
 * Bounded horizontal draft photo attachment strip with `>= 48dp` preview and remove targets,
 * size/capacity feedback, and lightbox preview hook.
 */
@Composable
fun PhotoAttachmentDraftStrip(
    state: PhotoAttachmentDraftState,
    onRemove: (String) -> Unit,
    modifier: Modifier = Modifier,
    onPreview: ((DraftPhotoAttachment, Int) -> Unit)? = null,
    rejectionMessage: String? = null,
    onDismissRejection: (() -> Unit)? = null,
) {
    if (state.items.isEmpty() && rejectionMessage == null) return

    val colors = GoatTheme.colors
    Column(
        modifier = modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        if (rejectionMessage != null) {
            GoatFeedbackBanner(
                message = rejectionMessage,
                isWarning = true,
                onDismiss = onDismissRejection,
            )
        }

        if (state.items.isNotEmpty()) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text(
                    text = "${state.items.size} / ${state.maxCount} photos",
                    style = GoatTokens.TabularNumericStyle,
                    color = colors.foregroundMuted,
                )
                Text(
                    text = formatAttachmentByteSize(state.totalBytes),
                    style = GoatTokens.TabularNumericStyle,
                    color = colors.foregroundMuted,
                )
            }

            LazyRow(
                contentPadding = PaddingValues(horizontal = 2.dp),
                horizontalArrangement = Arrangement.spacedBy(10.dp),
                modifier = Modifier.fillMaxWidth(),
            ) {
                items(items = state.items, key = { it.id }) { item ->
                    val index = state.items.indexOf(item)
                    DraftPhotoTile(
                        item = item,
                        onPreview = onPreview?.let { callback -> { callback(item, index) } },
                        onRemove = { onRemove(item.id) },
                    )
                }
            }
        }
    }
}

@Composable
private fun DraftPhotoTile(
    item: DraftPhotoAttachment,
    onPreview: (() -> Unit)?,
    onRemove: () -> Unit,
) {
    val colors = GoatTheme.colors
    Surface(
        shape = RoundedCornerShape(14.dp),
        color = colors.groupedCard,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = Modifier.height(88.dp),
    ) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            modifier = Modifier.padding(start = 6.dp, top = 6.dp, bottom = 6.dp, end = 2.dp),
        ) {
            Box(
                contentAlignment = Alignment.Center,
                modifier = Modifier
                    .size(72.dp)
                    .clip(RoundedCornerShape(10.dp))
                    .background(colors.screen)
                    .then(
                        if (onPreview != null) {
                            Modifier
                                .clickable(role = Role.Button, onClick = onPreview)
                                .semantics {
                                    contentDescription = "Preview ${item.displayName}, ${item.sizeLabel}"
                                }
                        } else {
                            Modifier
                        },
                    ),
            ) {
                if (item.thumbnail != null) {
                    Image(
                        bitmap = item.thumbnail,
                        contentDescription = null,
                        contentScale = ContentScale.Crop,
                        modifier = Modifier.fillMaxSize(),
                    )
                } else {
                    Icon(
                        imageVector = Icons.Outlined.Image,
                        contentDescription = null,
                        tint = colors.foregroundMuted,
                        modifier = Modifier.size(24.dp),
                    )
                }
            }

            Column(
                modifier = Modifier
                    .padding(start = 8.dp)
                    .heightIn(min = GoatTokens.MinTouchTarget),
                verticalArrangement = Arrangement.Center,
            ) {
                Text(
                    text = item.displayName,
                    style = MaterialTheme.typography.labelMedium,
                    color = colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                Spacer(modifier = Modifier.height(2.dp))
                Text(
                    text = item.sizeLabel,
                    style = GoatTokens.TabularNumericStyle,
                    color = colors.foregroundMuted,
                    maxLines = 1,
                )
            }

            IconButton(
                onClick = onRemove,
                modifier = Modifier.size(GoatTokens.MinTouchTarget),
            ) {
                Box(
                    contentAlignment = Alignment.Center,
                    modifier = Modifier
                        .size(24.dp)
                        .background(colors.card, CircleShape),
                ) {
                    Icon(
                        imageVector = Icons.Outlined.Close,
                        contentDescription = "Remove ${item.displayName}",
                        tint = colors.foreground,
                        modifier = Modifier.size(14.dp),
                    )
                }
            }
        }
    }
}
