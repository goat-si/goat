package si.goat.mobile.features.composerattach

import si.goat.mobile.core.AttachmentKind
import si.goat.mobile.core.ComposerAttachment
import si.goat.mobile.core.ThreadPersistenceState
import java.util.Locale
import kotlin.math.ceil
import kotlin.math.max
import kotlin.math.min

/** Mirrors `packages/contracts/src/chatAttachment.ts:14-17`. */
const val COMPOSER_MAX_ATTACHMENTS: Int = 100
const val COMPOSER_MAX_IMAGE_BYTES: Long = 10L * 1024L * 1024L
const val COMPOSER_MAX_FILE_BYTES: Long = 50L * 1024L * 1024L

/** `PROVIDER_SEND_TURN_MAX_TOTAL_IMAGE_BYTES` (packages/contracts/src/chatAttachment.ts:16). */
const val COMPOSER_MAX_TOTAL_IMAGE_BYTES: Long = 80L * 1024L * 1024L

/** Verbatim contract copy (packages/contracts/src/chatAttachment.ts:223). */
const val PROVIDER_TOTAL_IMAGE_LIMIT_MESSAGE: String =
    "Images can total up to 80 MiB per message or question response. Use smaller images or send fewer at once."

private val PROVIDER_IMAGE_MIME_TYPES = setOf("image/gif", "image/jpeg", "image/png", "image/webp")

/**
 * Mirrors the contract's send-time `getProviderAttachmentLimitError` (packages/contracts/src/chatAttachment.ts:208-225):
 * at most [COMPOSER_MAX_ATTACHMENTS] attachments, and images (image kind or a supported image MIME type) totalling at
 * most [COMPOSER_MAX_TOTAL_IMAGE_BYTES]. Returns the contract's message, or null when the set can be sent.
 */
fun providerAttachmentLimitError(attachments: List<ComposerAttachment>): String? {
    if (attachments.size > COMPOSER_MAX_ATTACHMENTS) {
        return "You can attach up to $COMPOSER_MAX_ATTACHMENTS files per message or question response."
    }
    val imageBytes = attachments.sumOf { attachment ->
        val isImage = attachment.kind == AttachmentKind.IMAGE ||
            attachment.mimeType?.lowercase(Locale.ROOT) in PROVIDER_IMAGE_MIME_TYPES
        if (isImage) attachment.sizeBytes ?: 0L else 0L
    }
    return if (imageBytes > COMPOSER_MAX_TOTAL_IMAGE_BYTES) PROVIDER_TOTAL_IMAGE_LIMIT_MESSAGE else null
}

/** Exact RN alert titles from `apps/mobile/src/state/use-composer-attachment-actions.ts`. */
const val ALERT_TITLE_ATTACH_MEDIA: String = "Could not attach photo or video"
const val ALERT_TITLE_ATTACH_FILE: String = "Could not attach file"
const val ALERT_TITLE_TAKE_PHOTO: String = "Could not take photo"
const val ERROR_SERVER_UNSUPPORTED_FILES: String = "This server does not support file attachments."

/** Exact RN alert copy from `apps/mobile/src/features/threads/QuestionAttachments.tsx:116,125,180,185`. */
const val QUESTION_TOO_MANY_ATTACHMENTS_MESSAGE: String = "Too many attachments."
const val QUESTION_TRY_AGAIN_MESSAGE: String = "Try again."

/** Exact RN accessibility label from `ComposerAttachmentButton.tsx:62`. */
const val ADD_ATTACHMENT_A11Y_LABEL: String = "Add attachment"

/**
 * Per-question attachment draft key mirroring RN
 * `apps/mobile/src/state/question-attachments.ts:10-16` (`questionAttachmentDraftKey`).
 */
data class QuestionAttachmentKey(
    val askId: String,
    val questionId: String = askId,
)

/**
 * Capability + `allowCustomAnswer` gate mirroring RN
 * `apps/mobile/src/features/threads/QuestionAttachments.tsx:133-136,188`.
 */
fun canShowQuestionAttachments(
    allowCustomAnswer: Boolean,
    capabilitySupported: Boolean,
): Boolean = allowCustomAnswer && capabilitySupported

/**
 * Attachments on other questions of the same ask request, which share
 * `PROVIDER_SEND_TURN_MAX_ATTACHMENTS` (`QuestionAttachments.tsx:78-88`).
 */
fun otherQuestionsAttachmentCount(
    attachmentsByQuestion: Map<QuestionAttachmentKey, List<ComposerAttachment>>,
    askId: String,
    questionId: String,
): Int = attachmentsByQuestion.entries
    .filter { (key, _) -> key.askId == askId && key.questionId != questionId }
    .sumOf { (_, list) -> list.size }

/** Total attachment count across every question of [askId]. */
fun totalRequestQuestionAttachmentCount(
    attachmentsByQuestion: Map<QuestionAttachmentKey, List<ComposerAttachment>>,
    askId: String,
): Int = attachmentsByQuestion.entries
    .filter { (key, _) -> key.askId == askId }
    .sumOf { (_, list) -> list.size }

/** Remaining shared attachment slots for all questions of [askId]. */
fun remainingQuestionAttachmentSlots(
    attachmentsByQuestion: Map<QuestionAttachmentKey, List<ComposerAttachment>>,
    askId: String,
): Int = (COMPOSER_MAX_ATTACHMENTS - totalRequestQuestionAttachmentCount(attachmentsByQuestion, askId))
    .coerceAtLeast(0)

/**
 * Builds the question-card `+` attachment menu matching RN `QuestionAttachments.tsx:189-195`
 * (Photo Library, Take Photo, and Choose Files when supported; no Media Studio or Persistence mode).
 */
fun buildQuestionAttachmentMenuItems(
    supportsFiles: Boolean,
): List<ComposerAttachmentMenuItem> = buildComposerAttachmentMenuItems(
    ComposerAttachmentMenuConfig(
        supportsFiles = supportsFiles,
        isDraft = true,
        canOpenMediaStudio = false,
        persistence = null,
    ),
)

/** Mirrors `apps/mobile/src/features/threads/QuestionAttachments.tsx:177-181`. */
fun questionAttachmentFailureDialog(
    isCamera: Boolean,
    error: String?,
    rejectedCount: Int,
): ComposerAttachDialogState? {
    val hasError = !error.isNullOrBlank()
    if (!hasError && rejectedCount <= 0) return null
    return ComposerAttachDialogState(
        title = if (isCamera) ALERT_TITLE_TAKE_PHOTO else ALERT_TITLE_ATTACH_FILE,
        message = if (hasError) error!! else QUESTION_TOO_MANY_ATTACHMENTS_MESSAGE,
    )
}

enum class ComposerAttachmentMenuActionId {
    PHOTOS,
    CAMERA,
    FILES,
    MEDIA_STUDIO,
    PERSISTENCE,
}

data class ComposerAttachmentMenuItem(
    val id: ComposerAttachmentMenuActionId,
    val title: String,
    val subtitle: String? = null,
    val checked: Boolean? = null,
    val enabled: Boolean = true,
)

data class ComposerAttachmentMenuConfig(
    val supportsFiles: Boolean,
    val isDraft: Boolean,
    val canOpenMediaStudio: Boolean,
    val persistence: ThreadPersistenceState?,
)

/**
 * Builds the composer `+` menu items in exact RN Android top-to-bottom order and English copy
 * (`apps/mobile/src/features/threads/ComposerAttachmentButton.tsx:33-57`).
 */
fun buildComposerAttachmentMenuItems(
    config: ComposerAttachmentMenuConfig,
): List<ComposerAttachmentMenuItem> = buildList {
    add(
        ComposerAttachmentMenuItem(
            id = ComposerAttachmentMenuActionId.PHOTOS,
            title = "Photo Library",
        ),
    )
    add(
        ComposerAttachmentMenuItem(
            id = ComposerAttachmentMenuActionId.CAMERA,
            title = "Take Photo",
        ),
    )
    if (config.supportsFiles) {
        add(
            ComposerAttachmentMenuItem(
                id = ComposerAttachmentMenuActionId.FILES,
                title = "Choose Files",
            ),
        )
    }
    if (!config.isDraft && config.canOpenMediaStudio) {
        add(
            ComposerAttachmentMenuItem(
                id = ComposerAttachmentMenuActionId.MEDIA_STUDIO,
                title = "Media Studio",
            ),
        )
    }
    val persistence = config.persistence
    if (persistence != null && persistence.supported) {
        add(
            ComposerAttachmentMenuItem(
                id = ComposerAttachmentMenuActionId.PERSISTENCE,
                title = "Persistence mode",
                subtitle = "Keeps working on longer tasks in this thread. May use more time and tokens.",
                checked = persistence.enabled,
                enabled = !persistence.disabled,
            ),
        )
    }
}

sealed interface ComposerMediaPickerPlan {
    data object LimitReached : ComposerMediaPickerPlan
    data class Single(val includeVideo: Boolean) : ComposerMediaPickerPlan
    data class Multiple(val maxItems: Int, val includeVideo: Boolean) : ComposerMediaPickerPlan
}

/**
 * Resolves the Android system Photo Picker launch plan from the composer's remaining slots.
 * `PickMultipleVisualMedia(maxItems)` requires `maxItems >= 2`; 1 slot uses single `PickVisualMedia`.
 */
fun resolveComposerMediaPickerPlan(
    existingCount: Int,
    maxVideoBytes: Long?,
    platformMaxItems: Int = COMPOSER_MAX_ATTACHMENTS,
): ComposerMediaPickerPlan {
    val remaining = COMPOSER_MAX_ATTACHMENTS - existingCount.coerceAtLeast(0)
    val includeVideo = maxVideoBytes != null
    return when {
        remaining <= 0 -> ComposerMediaPickerPlan.LimitReached
        remaining == 1 -> ComposerMediaPickerPlan.Single(includeVideo = includeVideo)
        else -> {
            val capped = min(remaining, platformMaxItems.coerceAtLeast(2))
            if (capped <= 1) {
                ComposerMediaPickerPlan.Single(includeVideo = includeVideo)
            } else {
                ComposerMediaPickerPlan.Multiple(maxItems = capped, includeVideo = includeVideo)
            }
        }
    }
}

/** Mirrors `packages/client-runtime/src/state/attachments.ts:209`. */
fun clampFileAttachmentUploadBytes(advertisedMaxUploadBytes: Long): Long =
    min(advertisedMaxUploadBytes.coerceAtLeast(0L), COMPOSER_MAX_FILE_BYTES)

/** Mirrors `packages/client-runtime/src/state/attachments.ts:220`. */
fun fileAttachmentTooLargeMessage(name: String, maxUploadBytes: Long): String {
    val oneMb = 1024L * 1024L
    val oneKb = 1024L
    val maxUploadSize = when {
        maxUploadBytes >= oneMb && maxUploadBytes % oneMb == 0L -> "${maxUploadBytes / oneMb} MB"
        maxUploadBytes >= oneKb && maxUploadBytes % oneKb == 0L -> "${maxUploadBytes / oneKb} KB"
        else -> "$maxUploadBytes ${if (maxUploadBytes == 1L) "byte" else "bytes"}"
    }
    return "'$name' exceeds the $maxUploadSize attachment limit."
}

/** Mirrors `packages/client-runtime/src/state/attachments.ts:213`. */
fun formatComposerAttachmentSize(sizeBytes: Long): String {
    val safe = sizeBytes.coerceAtLeast(0L)
    if (safe == 0L) return "0 bytes"
    val kilobytes = max(1L, ceil(safe.toDouble() / 1024.0).toLong())
    return if (kilobytes >= 1024L) {
        String.format(Locale.US, "%.1f MB", safe.toDouble() / (1024.0 * 1024.0))
    } else {
        "$kilobytes KB"
    }
}

fun maxAttachmentsError(forFiles: Boolean): String = if (forFiles) {
    "You can attach up to $COMPOSER_MAX_ATTACHMENTS files per message."
} else {
    "You can attach up to $COMPOSER_MAX_ATTACHMENTS attachments per message."
}

private val IMAGE_EXTENSIONS = setOf("jpg", "jpeg", "png", "gif", "webp", "heic", "heif", "bmp")
private val VIDEO_EXTENSIONS = setOf("mp4", "mov", "m4v", "webm", "avi", "mkv", "3gp")

fun isImageMimeOrExtension(name: String, mimeType: String?): Boolean {
    val normalized = mimeType?.trim()?.lowercase(Locale.US).orEmpty()
    if (normalized.startsWith("image/")) return true
    val ext = name.substringAfterLast('.', "").lowercase(Locale.US)
    return ext in IMAGE_EXTENSIONS
}

fun isVideoMimeOrExtension(name: String, mimeType: String?): Boolean {
    val normalized = mimeType?.trim()?.lowercase(Locale.US).orEmpty()
    if (normalized.startsWith("video/")) return true
    val ext = name.substringAfterLast('.', "").lowercase(Locale.US)
    return ext in VIDEO_EXTENSIONS
}

/** Mirrors `apps/mobile/src/lib/composerImages.ts:716` (`ComposerCameraRefusal`). */
enum class ComposerCameraRefusal {
    PERMISSION_DENIED,
    PERMISSION_DISMISSED,
    CAMERA_UNAVAILABLE,
}

data class ComposerAttachDialogState(
    val title: String,
    val message: String,
    val primaryActionLabel: String = "OK",
    val secondaryActionLabel: String? = null,
    val opensAppSettings: Boolean = false,
)

/** Mirrors `apps/mobile/src/features/threads/composerCameraRefusal.ts:13-36`. */
fun cameraRefusalDialog(refusal: ComposerCameraRefusal): ComposerAttachDialogState = when (refusal) {
    ComposerCameraRefusal.PERMISSION_DENIED -> ComposerAttachDialogState(
        title = "Camera access needed",
        message = "Camera access was denied for this app. Open Settings to enable it.",
        primaryActionLabel = "Open Settings",
        secondaryActionLabel = "Cancel",
        opensAppSettings = true,
    )
    ComposerCameraRefusal.PERMISSION_DISMISSED -> ComposerAttachDialogState(
        title = "Camera access needed",
        message = "Camera access is off. Tap Take Photo again to allow it.",
    )
    ComposerCameraRefusal.CAMERA_UNAVAILABLE -> ComposerAttachDialogState(
        title = "Camera unavailable",
        message = "This device has no camera to take a photo with. Choose one from your Photo Library instead.",
    )
}

/** Mirrors `apps/mobile/src/state/use-composer-attachment-actions.ts:52-60` (`report`). */
fun attachmentFailureDialog(
    title: String,
    error: String?,
    rejectedCount: Int,
): ComposerAttachDialogState? {
    val problems = buildList {
        if (!error.isNullOrBlank()) add(error)
        if (rejectedCount > 0) add(maxAttachmentsError(forFiles = false))
    }
    if (problems.isEmpty()) return null
    return ComposerAttachDialogState(
        title = title,
        message = problems.joinToString("\n\n"),
    )
}

data class CandidateAttachmentInput(
    val id: String,
    val name: String,
    val uriString: String,
    val mimeType: String?,
    val sizeBytes: Long,
    val isVideo: Boolean = false,
    val isImage: Boolean = false,
    val unreadable: Boolean = false,
)

data class AttachmentValidationOutcome(
    val accepted: List<ComposerAttachment>,
    val error: String?,
)

/**
 * Validates photo/video library picks using RN `pickLibraryMedia` rules
 * (`apps/mobile/src/lib/composerImages.ts:942-1111`).
 */
fun validatePickedMediaCandidates(
    existingCount: Int,
    maxVideoBytes: Long?,
    candidates: List<CandidateAttachmentInput>,
): AttachmentValidationOutcome {
    val remaining = COMPOSER_MAX_ATTACHMENTS - existingCount.coerceAtLeast(0)
    if (remaining <= 0) {
        return AttachmentValidationOutcome(
            accepted = emptyList(),
            error = maxAttachmentsError(forFiles = false),
        )
    }

    val accepted = mutableListOf<ComposerAttachment>()
    var error: String? = null
    val clampedVideoMax = maxVideoBytes?.let(::clampFileAttachmentUploadBytes)

    for (candidate in candidates) {
        if (accepted.size >= remaining) {
            error = maxAttachmentsError(forFiles = false)
            break
        }
        val normalizedMime = candidate.mimeType?.trim()?.lowercase(Locale.US).orEmpty()
        val treatAsVideo = candidate.isVideo || isVideoMimeOrExtension(candidate.name, normalizedMime)
        val treatAsImage = !treatAsVideo && (candidate.isImage || isImageMimeOrExtension(candidate.name, normalizedMime))

        if (treatAsVideo) {
            if (clampedVideoMax == null) {
                error = "Video attachments are unavailable here."
                continue
            }
            val videoName = candidate.name.trim().ifEmpty { "video" }
            if (candidate.unreadable || candidate.sizeBytes <= 0L) {
                error = "'$videoName' is empty or could not be read."
                continue
            }
            if (candidate.sizeBytes > clampedVideoMax) {
                error = fileAttachmentTooLargeMessage(videoName, clampedVideoMax)
                continue
            }
            accepted += ComposerAttachment(
                id = candidate.id,
                name = videoName,
                kind = AttachmentKind.FILE,
                sizeLabel = formatComposerAttachmentSize(candidate.sizeBytes),
                uriString = candidate.uriString,
                mimeType = normalizedMime.ifEmpty { "video/mp4" },
                sizeBytes = candidate.sizeBytes,
            )
            continue
        }

        if (!treatAsImage) {
            val fallbackName = candidate.name.trim().ifEmpty { "image" }
            error = "Unsupported file type for '$fallbackName'."
            continue
        }

        val imageName = candidate.name.trim().ifEmpty { "image" }
        if (candidate.unreadable) {
            error = "Failed to read '$imageName'."
            continue
        }
        if (candidate.sizeBytes <= 0L || candidate.sizeBytes > COMPOSER_MAX_IMAGE_BYTES) {
            error = "'$imageName' exceeds the 10 MB attachment limit."
            continue
        }
        accepted += ComposerAttachment(
            id = candidate.id,
            name = imageName,
            kind = AttachmentKind.IMAGE,
            sizeLabel = formatComposerAttachmentSize(candidate.sizeBytes),
            uriString = candidate.uriString,
            mimeType = normalizedMime.ifEmpty { "image/jpeg" },
            sizeBytes = candidate.sizeBytes,
        )
    }

    return AttachmentValidationOutcome(accepted = accepted, error = error)
}

/**
 * Validates file picker picks using RN `pickComposerFilesNow` rules
 * (`apps/mobile/src/lib/composerImages.ts:535-653`).
 */
fun validatePickedFileCandidates(
    existingCount: Int,
    maxFileBytes: Long?,
    candidates: List<CandidateAttachmentInput>,
): AttachmentValidationOutcome {
    if (maxFileBytes == null) {
        return AttachmentValidationOutcome(
            accepted = emptyList(),
            error = ERROR_SERVER_UNSUPPORTED_FILES,
        )
    }
    val remaining = COMPOSER_MAX_ATTACHMENTS - existingCount.coerceAtLeast(0)
    if (remaining <= 0) {
        return AttachmentValidationOutcome(
            accepted = emptyList(),
            error = maxAttachmentsError(forFiles = true),
        )
    }

    val clampedMaxBytes = clampFileAttachmentUploadBytes(maxFileBytes)
    val accepted = mutableListOf<ComposerAttachment>()
    var error: String? = null
    var exceededLimit = false

    for (candidate in candidates) {
        if (accepted.size >= remaining) {
            exceededLimit = true
            break
        }
        val safeName = candidate.name.trim().ifEmpty { "file" }
        val normalizedMime = candidate.mimeType?.trim()?.lowercase(Locale.US).orEmpty()
        val isImage = isImageMimeOrExtension(safeName, normalizedMime)
        val effectiveMaxBytes = if (isImage) max(clampedMaxBytes, COMPOSER_MAX_IMAGE_BYTES) else clampedMaxBytes

        if (candidate.unreadable || candidate.sizeBytes <= 0L) {
            error = "'$safeName' is empty or could not be read."
            continue
        }
        if (candidate.sizeBytes > effectiveMaxBytes) {
            error = fileAttachmentTooLargeMessage(safeName, effectiveMaxBytes)
            continue
        }

        val kind = if (isImage && candidate.sizeBytes <= COMPOSER_MAX_IMAGE_BYTES) {
            AttachmentKind.IMAGE
        } else {
            AttachmentKind.FILE
        }
        accepted += ComposerAttachment(
            id = candidate.id,
            name = safeName,
            kind = kind,
            sizeLabel = formatComposerAttachmentSize(candidate.sizeBytes),
            uriString = candidate.uriString,
            mimeType = normalizedMime.ifEmpty { "application/octet-stream" },
            sizeBytes = candidate.sizeBytes,
        )
    }

    if (exceededLimit) {
        error = maxAttachmentsError(forFiles = true)
    }
    return AttachmentValidationOutcome(accepted = accepted, error = error)
}

/**
 * Validates one captured camera photo using RN `attachCameraShot` / `captureComposerPhotoNow` rules
 * (`apps/mobile/src/lib/composerImages.ts:785-835`).
 */
fun validateCapturedPhotoCandidate(
    existingCount: Int,
    candidate: CandidateAttachmentInput?,
): AttachmentValidationOutcome {
    val remaining = COMPOSER_MAX_ATTACHMENTS - existingCount.coerceAtLeast(0)
    if (remaining <= 0) {
        return AttachmentValidationOutcome(
            accepted = emptyList(),
            error = maxAttachmentsError(forFiles = false),
        )
    }
    if (candidate == null) {
        return AttachmentValidationOutcome(accepted = emptyList(), error = null)
    }
    val name = candidate.name.trim().ifEmpty { "photo.jpg" }
    if (candidate.unreadable) {
        return AttachmentValidationOutcome(accepted = emptyList(), error = "Failed to read '$name'.")
    }
    if (candidate.sizeBytes <= 0L || candidate.sizeBytes > COMPOSER_MAX_IMAGE_BYTES) {
        return AttachmentValidationOutcome(
            accepted = emptyList(),
            error = "'$name' exceeds the 10 MB attachment limit.",
        )
    }
    return AttachmentValidationOutcome(
        accepted = listOf(
            ComposerAttachment(
                id = candidate.id,
                name = name,
                kind = AttachmentKind.IMAGE,
                sizeLabel = formatComposerAttachmentSize(candidate.sizeBytes),
                uriString = candidate.uriString,
                mimeType = candidate.mimeType?.trim()?.lowercase(Locale.US)?.ifEmpty { "image/jpeg" }
                    ?: "image/jpeg",
                sizeBytes = candidate.sizeBytes,
            ),
        ),
        error = null,
    )
}
