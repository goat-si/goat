package si.goat.mobile.features.bots.chat

import android.content.Context
import android.net.Uri
import android.provider.OpenableColumns
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.runtime.Immutable
import java.util.Locale
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import si.goat.mobile.core.ffi.QuotedMessage
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.detail.ComposerDispatchMode
import si.goat.mobile.features.threads.attach.COMPOSER_MAX_FILE_BYTES
import si.goat.mobile.features.threads.attach.COMPOSER_MAX_IMAGE_BYTES
import si.goat.mobile.features.threads.attach.clampFileAttachmentUploadBytes
import si.goat.mobile.features.threads.attach.inferVideoMimeType
import si.goat.mobile.features.threads.attach.isImageMimeOrExtension
import si.goat.mobile.features.threads.attach.isVideoMimeOrExtension
import si.goat.mobile.features.threads.attach.ComposerImageConversion
import si.goat.mobile.features.threads.attach.CandidateAttachmentInput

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
    unreadable: Boolean = false,
): GoatBotAttachmentResolution {
    val cleanName = name.trim().ifEmpty { if (fromVisualMediaPicker) "media" else "file" }
    val normalizedMime = mimeType?.trim()?.substringBefore(';')?.trim()?.lowercase().orEmpty()
    val isVideo = isVideoMimeOrExtension(cleanName, normalizedMime)
    val isImage = !isVideo && (
        isImageMimeOrExtension(cleanName, normalizedMime) ||
            (fromVisualMediaPicker && normalizedMime.isEmpty())
        )

    if (unreadable || sizeBytes <= 0L) {
        return GoatBotAttachmentResolution(
            errorMessage = "'$cleanName' is empty or could not be read.",
        )
    }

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

    if (isImage) {
        if (sizeBytes > COMPOSER_MAX_IMAGE_BYTES) {
            return GoatBotAttachmentResolution(
                errorMessage = "'$cleanName' exceeds the 10 MB image limit.",
            )
        }
    } else {
        val clampedFileMax = maxVideoBytes?.let(::clampFileAttachmentUploadBytes)
            ?: return GoatBotAttachmentResolution(errorMessage = "Files are not supported on this host.")
        if (sizeBytes > clampedFileMax) {
            return GoatBotAttachmentResolution(
                errorMessage = "'$cleanName' exceeds the ${formatByteSize(clampedFileMax)} upload limit.",
            )
        }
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
 * Pure non-snapshot external-clear tracker for [GoatBotComposerBarContent]: only advances
 * `externalRevision` when `sendGeneration` increments **and** `composerText` was actually cleared
 * to empty. When `sendFollowUp` runs or the user continues typing while `isSending == true`,
 * `composerText` stays non-empty so active Hangul IME composition and cursor are never clobbered.
 */
internal class GoatBotExternalClearTracker(
    initialSendGeneration: Int,
) {
    private var lastSendGeneration: Int = initialSendGeneration
    private var revision: Long = 0L

    fun previewRevision(sendGeneration: Int, composerText: String): Long =
        if (sendGeneration != lastSendGeneration && composerText.isEmpty()) {
            revision + 1L
        } else {
            revision
        }

    fun commit(sendGeneration: Int, composerText: String) {
        revision = previewRevision(sendGeneration, composerText)
        lastSendGeneration = sendGeneration
    }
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
    val botId: String?,
    val botName: String,
    val composerText: String,
    val sendGeneration: Int,
    val attachments: List<GoatBotDraftAttachment>,
    val canSend: Boolean,
    val preparingAttachments: Boolean,
    val attachmentsSupported: Boolean,
    val attachmentRelayUnavailable: Boolean,
    val maxUploadBytes: Long?,
    val composerMenuActions: List<GoatBotComposerMenuAction>,
    val selectedModel: ComposerSelection?,
    val availableModels: List<ComposerModelOption>,
    val placeholder: String,
    val canSubmit: Boolean,
    val isSending: Boolean,
    val showsStopAction: Boolean,
    val isStoppingRun: Boolean,
    val canResetSession: Boolean = false,
    /** Typing works while the computer is away when the message can wait on this phone. */
    val canType: Boolean = canSend,
    val followUpMode: ComposerDispatchMode? = null,
    /** The text belongs to a message the computer holds, whose files stay as they are. */
    val editsQueued: Boolean = false,
    /** The other bot the text is written to; null when it goes to this chat's own. */
    val target: GoatBotComposerTarget? = null,
    /** Whether the text can go to another bot of this computer. */
    val addressesBots: Boolean = true,
    /** What the text quotes. While a held message is edited, it is the quote of that one. */
    val quote: QuotedMessage? = null,
    /** Where the unsent words of this chat are kept. */
    val draftKey: String? = null,
) {
    /** The draft is more than its words, so a "yes" in it never answers an open request. */
    val hasExtras: Boolean get() = preparingAttachments || attachments.isNotEmpty() || quote != null
    val canAttach: Boolean get() = canType && attachmentsSupported && !editsQueued
}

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
        botId = snapshot?.botId,
        botName = botName,
        composerText = state.composerText,
        target = state.composerTarget?.takeIf { it.botId != snapshot?.botId && state.editingQueuedId == null },
        sendGeneration = state.sendGeneration,
        attachments = state.attachments,
        preparingAttachments = state.preparingAttachments,
        canSend = snapshot?.isOnline == true,
        attachmentsSupported = snapshot?.attachmentsSupported == true,
        attachmentRelayUnavailable = snapshot?.attachmentRelayUnavailable == true,
        maxUploadBytes = snapshot?.maxUploadBytes,
        composerMenuActions = state.composerMenuActions,
        selectedModel = snapshot?.selectedModel,
        availableModels = snapshot?.availableModels.orEmpty(),
        placeholder = goatBotComposerPlaceholder(state),
        canSubmit = state.canSubmit && !state.isSwitchingChat,
        isSending = state.isSending,
        showsStopAction = state.showsStopAction,
        isStoppingRun = state.isStoppingRun,
        canResetSession = snapshot?.canResetSession == true,
        canType = snapshot?.isOnline == true || snapshot?.keepsUnsent("", 0) == true || snapshot?.attachmentRelayUnavailable == true,
        followUpMode = state.offeredFollowUpMode(),
        editsQueued = state.editingQueuedId != null,
        addressesBots = state.editingQueuedId == null && snapshot?.addressesBots != false,
        quote = if (state.editingQueuedId != null) state.editingQueuedQuote else state.composerQuote,
        draftKey = snapshot?.draftKey,
    )
}

/** True when both are known chats and not the same one. A chat that only just got its thread is still the same chat. */
internal fun isAnotherChat(written: GoatBotFullSnapshot?, open: GoatBotFullSnapshot?): Boolean {
    val from = written?.activeThreadId?.takeIf { it.isNotBlank() } ?: return false
    val to = open?.activeThreadId?.takeIf { it.isNotBlank() } ?: return false
    return from != to || written.environmentId != open.environmentId
}

private data class CachedBotSkills(val loadedAtMs: Long, val skills: List<GoatBotTriggerSkill>)
private val botSkillCache = ConcurrentHashMap<String, CachedBotSkills>()
private const val BOT_SKILL_CACHE_TTL_MS = 30_000L

internal suspend fun loadBotSkillsCached(
    coreClient: GoatCoreClient,
    environmentId: String,
    nowMs: Long = System.currentTimeMillis(),
): List<GoatBotTriggerSkill> {
    val key = environmentId.trim()
    botSkillCache[key]?.takeIf { nowMs - it.loadedAtMs < BOT_SKILL_CACHE_TTL_MS }?.let { return it.skills }
    val res = runCatching {
        coreClient.settingsSuite.rescanGlobalSkills(environmentId = key, includeBuiltIn = true)
    }.getOrNull()
    val loaded = when (res) {
        is M4CResult.Success -> res.value.skills
            .filter { it.enabled && it.userInvocable }
            .distinctBy { it.name.lowercase(Locale.ROOT) }
            .map { GoatBotTriggerSkill(name = it.name, description = it.description.orEmpty()) }
        else -> emptyList()
    }
    if (loaded.isNotEmpty()) botSkillCache[key] = CachedBotSkills(nowMs, loaded)
    return loaded
}

private fun measureStreamBytesBounded(context: Context, uri: Uri, maxAllowedBytes: Long): Long? = try {
    val stream = context.contentResolver.openInputStream(uri) ?: return null
    val buffer = ByteArray(16 * 1024)
    var total = 0L
    stream.use { input ->
        while (true) {
            val read = input.read(buffer)
            if (read <= 0) break
            total += read.toLong()
            if (maxAllowedBytes > 0L && total > maxAllowedBytes) break
        }
    }
    total
} catch (cancelled: CancellationException) {
    throw cancelled
} catch (_: Throwable) {
    null
}

/**
 * Resolves display name, MIME type, and bounded stream size off the main thread so `ContentResolver`
 * queries and stream reads never jank the UI or accept unreadable/oversized videos with missing
 * `OpenableColumns.SIZE`.
 */
internal suspend fun resolveGoatBotAttachmentFromUri(
    context: Context,
    uri: Uri,
    fromVisualMediaPicker: Boolean,
    maxVideoBytes: Long?,
    dispatcher: CoroutineDispatcher = Dispatchers.IO,
): GoatBotAttachmentResolution = withContext(dispatcher) {
    var name = uri.lastPathSegment?.substringAfterLast('/')?.takeIf { it.isNotBlank() }
        ?: if (fromVisualMediaPicker) "media" else "file"
    var queriedSize: Long? = null
    val mimeType = runCatching { context.contentResolver.getType(uri) }.getOrNull()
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
                        queriedSize = cursor.getLong(sizeIdx).takeIf { it >= 0L }
                    }
                }
            }
    }
    val isVideo = isVideoMimeOrExtension(name, mimeType)
    val isImage = !isVideo && (isImageMimeOrExtension(name, mimeType) || (fromVisualMediaPicker && mimeType.isNullOrBlank()))
    val limit = when {
        isImage -> COMPOSER_MAX_IMAGE_BYTES
        else -> maxVideoBytes?.let(::clampFileAttachmentUploadBytes) ?: COMPOSER_MAX_FILE_BYTES
    }
    val measuredSize = if (queriedSize != null && queriedSize!! > limit) {
        queriedSize
    } else {
        measureStreamBytesBounded(context, uri, limit)
    }
    val picked = CandidateAttachmentInput(
        id = "${uri}-${UUID.randomUUID()}",
        name = name,
        uriString = uri.toString(),
        mimeType = mimeType,
        sizeBytes = measuredSize ?: 0L,
        isVideo = isVideo,
        isImage = isImage,
        unreadable = measuredSize == null,
    )
    // A photo over the limit is made smaller, as in a thread.
    val fitted = ComposerImageConversion.fit(context, uri, picked, resize = true)
    resolveGoatBotDraftAttachmentCandidate(
        id = fitted.id,
        name = fitted.name,
        uriString = fitted.uriString,
        mimeType = fitted.mimeType,
        sizeBytes = fitted.sizeBytes,
        fromVisualMediaPicker = fromVisualMediaPicker,
        maxVideoBytes = maxVideoBytes,
        unreadable = fitted.unreadable,
    )
}
