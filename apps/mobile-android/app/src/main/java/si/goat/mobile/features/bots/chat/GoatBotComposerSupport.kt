package si.goat.mobile.features.bots.chat

import android.content.Context
import android.net.Uri
import android.provider.OpenableColumns
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.runtime.Immutable
import java.util.UUID
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.attach.COMPOSER_MAX_IMAGE_BYTES
import si.goat.mobile.features.threads.attach.clampFileAttachmentUploadBytes
import si.goat.mobile.features.threads.attach.inferVideoMimeType
import si.goat.mobile.features.threads.attach.isImageMimeOrExtension
import si.goat.mobile.features.threads.attach.isVideoMimeOrExtension

/**
 * Resolves the Photo Picker visual media filter for GOAT Bot chat matching RN
 * `GoatBotComposerAttachments.tsx:25`: enables videos whenever the host supports attachments and
 * advertises a file upload cap (`maxUploadBytes != null`).
 */
internal fun resolveGoatBotMediaPickerType(
    attachmentsSupported: Boolean,
    maxUploadBytes: Long?,
): ActivityResultContracts.PickVisualMedia.VisualMediaType =
    if (attachmentsSupported && maxUploadBytes != null) {
        ActivityResultContracts.PickVisualMedia.ImageAndVideo
    } else {
        ActivityResultContracts.PickVisualMedia.ImageOnly
    }

internal data class GoatBotAttachmentResolution(
    val attachment: GoatBotDraftAttachment? = null,
    val errorMessage: String? = null,
)

/**
 * Classifies and validates a picked GOAT Bot attachment candidate so videos picked from the Photo
 * Library keep `isImage = false`, concrete video MIME types (`video/mp4`, `video/quicktime`,
 * `video/webm`), and upload size bounds instead of failing image-only upload assertions.
 */
internal fun resolveGoatBotDraftAttachmentCandidate(
    id: String,
    name: String,
    uriString: String,
    mimeType: String?,
    sizeBytes: Long,
    fromVisualMediaPicker: Boolean,
    maxVideoBytes: Long?,
): GoatBotAttachmentResolution {
    val cleanName = name.trim().ifEmpty { if (fromVisualMediaPicker) "media" else "file" }
    val normalizedMime = mimeType?.trim()?.substringBefore(';')?.trim()?.lowercase().orEmpty()
    val isVideo = isVideoMimeOrExtension(cleanName, normalizedMime)
    val isImage = !isVideo && (
        isImageMimeOrExtension(cleanName, normalizedMime) ||
            (fromVisualMediaPicker && normalizedMime.isEmpty())
        )

    if (isVideo) {
        val clampedMax = maxVideoBytes?.let(::clampFileAttachmentUploadBytes)
            ?: return GoatBotAttachmentResolution(errorMessage = "Videos are not supported on this host.")
        if (sizeBytes > clampedMax) {
            return GoatBotAttachmentResolution(
                errorMessage = "'$cleanName' exceeds the ${formatByteSize(clampedMax)} upload limit.",
            )
        }
        return GoatBotAttachmentResolution(
            attachment = GoatBotDraftAttachment(
                id = id,
                name = cleanName,
                mimeType = inferVideoMimeType(cleanName, normalizedMime),
                sizeBytes = sizeBytes,
                uriString = uriString,
                isImage = false,
            ),
        )
    }

    if (isImage && sizeBytes > COMPOSER_MAX_IMAGE_BYTES) {
        return GoatBotAttachmentResolution(
            errorMessage = "'$cleanName' exceeds the 10 MB image limit.",
        )
    }

    val effectiveMime = normalizedMime.ifEmpty {
        if (isImage) "image/jpeg" else "application/octet-stream"
    }
    return GoatBotAttachmentResolution(
        attachment = GoatBotDraftAttachment(
            id = id,
            name = cleanName,
            mimeType = effectiveMime,
            sizeBytes = sizeBytes,
            uriString = uriString,
            isImage = isImage,
        ),
    )
}

/**
 * Immutable composer-only projection of [GoatBotFullUiState] that excludes transcript `rows`,
 * `snapshot.entries`, and `snapshot.workTasks` so rapid bot tool-call updates do not recompose the
 * composer capsule or disturb active Hangul IME composition.
 */
@Immutable
internal data class GoatBotComposerRenderSlice(
    val conversationKey: String,
    val environmentId: String?,
    val activeThreadId: String?,
    val botName: String,
    val composerText: String,
    val sendGeneration: Int,
    val attachments: List<GoatBotDraftAttachment>,
    val canSend: Boolean,
    val attachmentsSupported: Boolean,
    val maxUploadBytes: Long?,
    val composerMenuActions: List<GoatBotComposerMenuAction>,
    val selectedModel: ComposerSelection?,
    val availableModels: List<ComposerModelOption>,
    val placeholder: String,
    val canSubmit: Boolean,
    val isSending: Boolean,
    val showsStopAction: Boolean,
    val isStoppingRun: Boolean,
)

internal fun buildGoatBotComposerRenderSlice(
    state: GoatBotFullUiState,
    botName: String,
): GoatBotComposerRenderSlice {
    val snapshot = state.snapshot
    val conversationKey = "${snapshot?.environmentId.orEmpty()}:${snapshot?.activeChatTabId ?: snapshot?.activeThreadId ?: "main"}"
    return GoatBotComposerRenderSlice(
        conversationKey = conversationKey,
        environmentId = snapshot?.environmentId,
        activeThreadId = snapshot?.activeThreadId,
        botName = botName,
        composerText = state.composerText,
        sendGeneration = state.sendGeneration,
        attachments = state.attachments,
        canSend = snapshot?.isOnline == true,
        attachmentsSupported = snapshot?.attachmentsSupported == true,
        maxUploadBytes = snapshot?.maxUploadBytes,
        composerMenuActions = state.composerMenuActions,
        selectedModel = snapshot?.selectedModel,
        availableModels = snapshot?.availableModels.orEmpty(),
        placeholder = goatBotComposerPlaceholder(state),
        canSubmit = state.canSubmit,
        isSending = state.isSending,
        showsStopAction = state.showsStopAction,
        isStoppingRun = state.isStoppingRun,
    )
}

internal fun resolveGoatBotAttachmentFromUri(
    context: Context,
    uri: Uri,
    fromVisualMediaPicker: Boolean,
    maxVideoBytes: Long?,
): GoatBotAttachmentResolution {
    var name = uri.lastPathSegment?.substringAfterLast('/')?.takeIf { it.isNotBlank() }
        ?: if (fromVisualMediaPicker) "media" else "file"
    var size = 0L
    val mimeType = context.contentResolver.getType(uri)
    runCatching {
        context.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE), null, null, null)
            ?.use { cursor ->
                if (cursor.moveToFirst()) {
                    val nameIdx = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                    val sizeIdx = cursor.getColumnIndex(OpenableColumns.SIZE)
                    if (nameIdx >= 0) {
                        cursor.getString(nameIdx)?.takeIf { it.isNotBlank() }?.let { name = it }
                    }
                    if (sizeIdx >= 0 && !cursor.isNull(sizeIdx)) {
                        size = cursor.getLong(sizeIdx).coerceAtLeast(0L)
                    }
                }
            }
    }
    return resolveGoatBotDraftAttachmentCandidate(
        id = "${uri}-${UUID.randomUUID()}",
        name = name,
        uriString = uri.toString(),
        mimeType = mimeType,
        sizeBytes = size,
        fromVisualMediaPicker = fromVisualMediaPicker,
        maxVideoBytes = maxVideoBytes,
    )
}
