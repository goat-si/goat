package si.goat.mobile.features.threads.attach

import si.goat.mobile.R
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ThreadPersistenceState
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
val PROVIDER_TOTAL_IMAGE_LIMIT_MESSAGE: ComposerAttachText =
    ComposerAttachText.Res(R.string.a8_composer_err_provider_total_image_limit)

private val PROVIDER_IMAGE_MIME_TYPES = setOf("image/gif", "image/jpeg", "image/png", "image/webp")

/**
 * Mirrors the contract's send-time `getProviderAttachmentLimitError` (packages/contracts/src/chatAttachment.ts:208-225):
 * at most [COMPOSER_MAX_ATTACHMENTS] attachments, and images (image kind or a supported image MIME type) totalling at
 * most [COMPOSER_MAX_TOTAL_IMAGE_BYTES]. Returns the contract's message, or null when the set can be sent.
 */
fun providerAttachmentLimitError(attachments: List<ComposerAttachment>): ComposerAttachText? {
    if (attachments.size > COMPOSER_MAX_ATTACHMENTS) {
        return ComposerAttachText.Res(R.string.a8_composer_err_provider_max_files, COMPOSER_MAX_ATTACHMENTS)
    }
    val imageBytes = attachments.sumOf { attachment ->
        val isImage = attachment.kind == AttachmentKind.IMAGE ||
            attachment.mimeType?.lowercase(Locale.ROOT) in PROVIDER_IMAGE_MIME_TYPES
        if (isImage) attachment.sizeBytes ?: 0L else 0L
    }
    return if (imageBytes > COMPOSER_MAX_TOTAL_IMAGE_BYTES) PROVIDER_TOTAL_IMAGE_LIMIT_MESSAGE else null
}

/** Exact RN alert titles from `apps/mobile/src/state/use-composer-attachment-actions.ts`. */
val ALERT_TITLE_ATTACH_MEDIA: ComposerAttachText =
    ComposerAttachText.Res(R.string.a8_composer_alert_title_attach_media)
val ALERT_TITLE_ATTACH_FILE: ComposerAttachText =
    ComposerAttachText.Res(R.string.a8_composer_alert_title_attach_file)
val ALERT_TITLE_TAKE_PHOTO: ComposerAttachText =
    ComposerAttachText.Res(R.string.a8_composer_alert_title_take_photo)
val ERROR_SERVER_UNSUPPORTED_FILES: ComposerAttachText =
    ComposerAttachText.Res(R.string.a8_composer_err_server_unsupported_files)

/** Exact RN alert copy from `apps/mobile/src/features/threads/QuestionAttachments.tsx:116,125,180,185`. */
val QUESTION_TOO_MANY_ATTACHMENTS_MESSAGE: ComposerAttachText =
    ComposerAttachText.Res(R.string.a8_composer_question_too_many_attachments)
val QUESTION_TRY_AGAIN_MESSAGE: ComposerAttachText =
    ComposerAttachText.Res(R.string.a8_composer_question_try_again)

/** Exact RN accessibility label from `ComposerAttachmentButton.tsx:62`. */
val ADD_ATTACHMENT_A11Y_LABEL: ComposerAttachText =
    ComposerAttachText.Res(R.string.a8_composer_add_attachment_a11y)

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

private fun ComposerAttachText?.nonBlankOrNull(): ComposerAttachText? = when (this) {
    null -> null
    is ComposerAttachText.Raw -> if (text.isBlank()) null else this
    is ComposerAttachText.Res -> this
    is ComposerAttachText.Joined -> if (parts.isEmpty()) null else this
}

/** Mirrors `apps/mobile/src/features/threads/QuestionAttachments.tsx:177-181`. */
fun questionAttachmentFailureDialog(
    isCamera: Boolean,
    error: ComposerAttachText?,
    rejectedCount: Int,
): ComposerAttachDialogState? {
    val nonBlankError = error.nonBlankOrNull()
    if (nonBlankError == null && rejectedCount <= 0) return null
    return ComposerAttachDialogState(
        title = if (isCamera) ALERT_TITLE_TAKE_PHOTO else ALERT_TITLE_ATTACH_FILE,
        message = nonBlankError ?: QUESTION_TOO_MANY_ATTACHMENTS_MESSAGE,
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
    val title: ComposerAttachText,
    val subtitle: ComposerAttachText? = null,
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
 * Builds the composer `+` menu items in exact RN Android top-to-bottom order and localized copy
 * (`apps/mobile/src/features/threads/ComposerAttachmentButton.tsx:33-57`).
 */
fun buildComposerAttachmentMenuItems(
    config: ComposerAttachmentMenuConfig,
): List<ComposerAttachmentMenuItem> = buildList {
    add(
        ComposerAttachmentMenuItem(
            id = ComposerAttachmentMenuActionId.PHOTOS,
            title = ComposerAttachText.Res(R.string.a8_composer_menu_photo_library),
        ),
    )
    add(
        ComposerAttachmentMenuItem(
            id = ComposerAttachmentMenuActionId.CAMERA,
            title = ComposerAttachText.Res(R.string.a8_composer_menu_take_photo),
        ),
    )
    if (config.supportsFiles) {
        add(
            ComposerAttachmentMenuItem(
                id = ComposerAttachmentMenuActionId.FILES,
                title = ComposerAttachText.Res(R.string.a8_composer_menu_choose_files),
            ),
        )
    }
    if (!config.isDraft && config.canOpenMediaStudio) {
        add(
            ComposerAttachmentMenuItem(
                id = ComposerAttachmentMenuActionId.MEDIA_STUDIO,
                title = ComposerAttachText.Res(R.string.a8_composer_menu_media_studio),
            ),
        )
    }
    val persistence = config.persistence
    if (persistence != null && persistence.supported) {
        add(
            ComposerAttachmentMenuItem(
                id = ComposerAttachmentMenuActionId.PERSISTENCE,
                title = ComposerAttachText.Res(R.string.a8_composer_menu_persistence),
                subtitle = ComposerAttachText.Res(R.string.a8_composer_menu_persistence_subtitle),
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
fun fileAttachmentTooLargeMessage(name: String, maxUploadBytes: Long): ComposerAttachText {
    val oneMb = 1024L * 1024L
    val oneKb = 1024L
    val maxUploadSize = when {
        maxUploadBytes >= oneMb && maxUploadBytes % oneMb == 0L ->
            ComposerAttachText.Res(R.string.a8_composer_size_mb, maxUploadBytes / oneMb)
        maxUploadBytes >= oneKb && maxUploadBytes % oneKb == 0L ->
            ComposerAttachText.Res(R.string.a8_composer_size_kb, maxUploadBytes / oneKb)
        maxUploadBytes == 1L ->
            ComposerAttachText.Res(R.string.a8_composer_size_byte_singular, maxUploadBytes)
        else ->
            ComposerAttachText.Res(R.string.a8_composer_size_bytes_plural, maxUploadBytes)
    }
    return ComposerAttachText.Res(R.string.a8_composer_err_file_too_large, name, maxUploadSize)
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

fun maxAttachmentsError(forFiles: Boolean): ComposerAttachText = if (forFiles) {
    ComposerAttachText.Res(R.string.a8_composer_err_max_files, COMPOSER_MAX_ATTACHMENTS)
} else {
    ComposerAttachText.Res(R.string.a8_composer_err_max_attachments, COMPOSER_MAX_ATTACHMENTS)
}

private val IMAGE_EXTENSIONS = setOf("jpg", "jpeg", "png", "gif", "webp", "heic", "heif", "bmp")
private val VIDEO_EXTENSIONS = setOf("mp4", "mov", "m4v", "webm", "avi", "mkv", "3gp", "ogv")

fun isImageMimeOrExtension(name: String, mimeType: String?): Boolean {
    val normalized = mimeType?.trim()?.lowercase(Locale.US).orEmpty()
    if (normalized.startsWith("image/")) return true
    val ext = name.substringAfterLast('.', "").lowercase(Locale.US)
    return ext in IMAGE_EXTENSIONS
}

fun isVideoMimeOrExtension(name: String, mimeType: String?): Boolean {
    val normalized = mimeType?.trim()?.lowercase(Locale.US).orEmpty()
    if (normalized.startsWith("video/") && normalized != "video/mp2t" && normalized != "video/vnd.dlna.mpeg-tts") return true
    val cleanName = name.substringBefore('?').substringBefore('#')
    val ext = cleanName.substringAfterLast('.', "").lowercase(Locale.US)
    return ext in VIDEO_EXTENSIONS
}

/**
 * Resolves a concrete video MIME type from an explicit MIME type or filename extension
 * (`video/mp4`, `video/quicktime`, `video/webm`, etc.) so `.mov` and `.webm` attachments never
 * degrade to `"video/mp4"` when `ContentResolver.getType` returns null.
 */
fun inferVideoMimeType(name: String, mimeType: String?): String {
    val normalized = mimeType?.trim()?.substringBefore(';')?.trim()?.lowercase(Locale.US).orEmpty()
    if (normalized.startsWith("video/") && normalized != "video/mp2t" && normalized != "video/vnd.dlna.mpeg-tts") {
        return normalized
    }
    val cleanName = name.substringBefore('?').substringBefore('#')
    return when (cleanName.substringAfterLast('.', "").lowercase(Locale.US)) {
        "mov" -> "video/quicktime"
        "webm" -> "video/webm"
        "mkv" -> "video/x-matroska"
        "avi" -> "video/x-msvideo"
        "ogv" -> "video/ogg"
        "3gp" -> "video/3gpp"
        "mp4", "m4v" -> "video/mp4"
        else -> "video/mp4"
    }
}

/** Mirrors `apps/mobile/src/lib/composerImages.ts:716` (`ComposerCameraRefusal`). */
enum class ComposerCameraRefusal {
    PERMISSION_DENIED,
    PERMISSION_DISMISSED,
    CAMERA_UNAVAILABLE,
}

data class ComposerAttachDialogState(
    val title: ComposerAttachText,
    val message: ComposerAttachText,
    val primaryActionLabel: ComposerAttachText = ComposerAttachText.Res(R.string.a8_composer_ok),
    val secondaryActionLabel: ComposerAttachText? = null,
    val opensAppSettings: Boolean = false,
)

/** Mirrors `apps/mobile/src/features/threads/composerCameraRefusal.ts:13-36`. */
fun cameraRefusalDialog(refusal: ComposerCameraRefusal): ComposerAttachDialogState = when (refusal) {
    ComposerCameraRefusal.PERMISSION_DENIED -> ComposerAttachDialogState(
        title = ComposerAttachText.Res(R.string.a8_composer_camera_access_needed_title),
        message = ComposerAttachText.Res(R.string.a8_composer_camera_denied_message),
        primaryActionLabel = ComposerAttachText.Res(R.string.a8_composer_open_settings),
        secondaryActionLabel = ComposerAttachText.Res(R.string.a8_composer_cancel),
        opensAppSettings = true,
    )
    ComposerCameraRefusal.PERMISSION_DISMISSED -> ComposerAttachDialogState(
        title = ComposerAttachText.Res(R.string.a8_composer_camera_access_needed_title),
        message = ComposerAttachText.Res(R.string.a8_composer_camera_dismissed_message),
    )
    ComposerCameraRefusal.CAMERA_UNAVAILABLE -> ComposerAttachDialogState(
        title = ComposerAttachText.Res(R.string.a8_composer_camera_unavailable_title),
        message = ComposerAttachText.Res(R.string.a8_composer_camera_unavailable_message),
    )
}

/** Mirrors `apps/mobile/src/state/use-composer-attachment-actions.ts:52-60` (`report`). */
fun attachmentFailureDialog(
    title: ComposerAttachText,
    error: ComposerAttachText?,
    rejectedCount: Int,
): ComposerAttachDialogState? {
    val problems = buildList {
        error.nonBlankOrNull()?.let { add(it) }
        if (rejectedCount > 0) add(maxAttachmentsError(forFiles = false))
    }
    if (problems.isEmpty()) return null
    val message = if (problems.size == 1) {
        problems.single()
    } else {
        ComposerAttachText.Joined("\n\n", problems)
    }
    return ComposerAttachDialogState(
        title = title,
        message = message,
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
    val error: ComposerAttachText?,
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
    var error: ComposerAttachText? = null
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
                error = ComposerAttachText.Res(R.string.a8_composer_err_video_unavailable)
                continue
            }
            val videoName = candidate.name.trim().ifEmpty { "video" }
            if (candidate.unreadable || candidate.sizeBytes <= 0L) {
                error = ComposerAttachText.Res(R.string.a8_composer_err_empty_or_unreadable, videoName)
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
                mimeType = inferVideoMimeType(videoName, normalizedMime),
                sizeBytes = candidate.sizeBytes,
            )
            continue
        }

        if (!treatAsImage) {
            val fallbackName = candidate.name.trim().ifEmpty { "image" }
            error = ComposerAttachText.Res(R.string.a8_composer_err_unsupported_file_type, fallbackName)
            continue
        }

        val imageName = candidate.name.trim().ifEmpty { "image" }
        if (candidate.unreadable) {
            error = ComposerAttachText.Res(R.string.a8_composer_err_failed_to_read, imageName)
            continue
        }
        if (candidate.sizeBytes <= 0L || candidate.sizeBytes > COMPOSER_MAX_IMAGE_BYTES) {
            error = ComposerAttachText.Res(R.string.a8_composer_err_image_too_large, imageName)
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
    var error: ComposerAttachText? = null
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
            error = ComposerAttachText.Res(R.string.a8_composer_err_empty_or_unreadable, safeName)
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
        return AttachmentValidationOutcome(
            accepted = emptyList(),
            error = ComposerAttachText.Res(R.string.a8_composer_err_failed_to_read, name),
        )
    }
    if (candidate.sizeBytes <= 0L || candidate.sizeBytes > COMPOSER_MAX_IMAGE_BYTES) {
        return AttachmentValidationOutcome(
            accepted = emptyList(),
            error = ComposerAttachText.Res(R.string.a8_composer_err_image_too_large, name),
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
