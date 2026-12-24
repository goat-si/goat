package si.goat.mobile.features.threads.newtask

import android.content.Context
import android.net.Uri
import java.io.ByteArrayOutputStream
import java.io.File
import java.util.UUID
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import si.goat.mobile.R
import si.goat.mobile.core.media.HostCallError
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.core.media.HostMediaPayload
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.richcontent.media.AttachmentDraftTarget
import si.goat.mobile.features.richcontent.media.NewTaskAttachmentSource
import si.goat.mobile.features.richcontent.media.PasteInlineResult
import si.goat.mobile.features.richcontent.media.canUnwrapPastedTextInline
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.attach.COMPOSER_MAX_FILE_BYTES
import si.goat.mobile.features.threads.attach.COMPOSER_MAX_IMAGE_BYTES
import si.goat.mobile.features.threads.attach.CandidateAttachmentInput
import si.goat.mobile.features.threads.attach.isImageMimeOrExtension
import si.goat.mobile.features.threads.attach.maxAttachmentsError
import si.goat.mobile.features.threads.attach.resolve
import si.goat.mobile.features.threads.attach.validatePickedFileCandidates
import si.goat.mobile.features.threads.attach.validatePickedMediaCandidates
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatStackEntry
import si.goat.mobile.navigation.GoatThreadTarget

/** The route that shows [attachment] of the open draft; its name, type and size are shown before the file loads. */
internal fun newTaskAttachmentRoute(attachment: ComposerAttachment): GoatRoute.NewTaskAttachment = GoatRoute.NewTaskAttachment(
    attachmentId = attachment.id,
    fileName = attachment.name,
    mimeType = attachment.mimeType,
    sizeBytes = attachment.sizeBytes,
)

/**
 * The draft an attachment route belongs to: the draft the route was opened from. The draft screen clears
 * [NewTaskFlowStore.activeRequestId] when the file covers it, so the stack decides first. A link names no draft, and
 * then the draft that holds the attachment is used.
 */
internal fun newTaskAttachmentRequestId(
    stack: List<GoatStackEntry>,
    store: NewTaskFlowStore,
    attachmentId: String,
): String? {
    fun holds(requestId: String) = store.all.value[requestId]?.attachments.orEmpty().any { it.id == attachmentId }
    val opened = stack.asReversed().firstNotNullOfOrNull { entry ->
        ((entry.route as? GoatRoute.Thread)?.target as? GoatThreadTarget.Draft)?.draft?.requestId?.takeIf(::holds)
    }
    return opened
        ?: store.activeRequestId?.takeIf(::holds)
        ?: store.all.value.keys.firstOrNull(::holds)
}

/** The files of one new-task draft, read from this phone: nothing is uploaded before the task is sent. */
internal class NewTaskDraftAttachmentSource(
    context: Context,
    private val coreClient: GoatCoreClient,
    private val store: NewTaskFlowStore,
    private val controller: NewTaskDraftController,
    private val requestId: String?,
    private val io: CoroutineDispatcher = Dispatchers.IO,
) : NewTaskAttachmentSource {
    private val app = context.applicationContext

    private fun draft(): NewTaskDraftState? = requestId?.let { store.all.value[it] }

    private fun attachment(id: String): ComposerAttachment? = draft()?.attachments?.firstOrNull { it.id == id }

    override suspend fun load(attachmentId: String): HostCallResult<HostMediaPayload> {
        val attachment = attachment(attachmentId) ?: return unavailable()
        val uri = attachment.uriString?.takeIf { it.isNotBlank() }?.let(Uri::parse) ?: return unavailable()
        val bytes = withContext(io) { readDraftFile(uri) } ?: return unavailable()
        return HostCallResult.Success(
            HostMediaPayload(
                name = attachment.name,
                mimeType = attachment.mimeType?.takeIf { it.isNotBlank() }
                    ?: withContext(io) { runCatching { app.contentResolver.getType(uri) }.getOrNull() }
                    ?: "application/octet-stream",
                bytes = bytes,
            ),
        )
    }

    private fun unavailable(): HostCallResult.Failure =
        HostCallResult.Failure(HostCallError(code = "not_found", message = app.getString(R.string.b22_draft_file_unavailable)))

    /** The file's bytes, or null when it is gone, its permission ended or it is over what a message takes. */
    private fun readDraftFile(uri: Uri): ByteArray? = try {
        app.contentResolver.openInputStream(uri)?.use { input ->
            val out = ByteArrayOutputStream()
            val buffer = ByteArray(READ_CHUNK_BYTES)
            var count = input.read(buffer)
            while (count >= 0 && out.size() + count <= COMPOSER_MAX_FILE_BYTES) {
                out.write(buffer, 0, count)
                count = input.read(buffer)
            }
            out.takeIf { count < 0 }?.toByteArray()
        }
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (_: Exception) {
        null
    }

    override fun canPasteInline(attachmentId: String): Boolean =
        draft()?.submitting == false && attachment(attachmentId) != null

    override fun pasteInline(attachmentId: String, text: String): PasteInlineResult {
        val draft = draft()?.takeUnless { it.submitting } ?: return PasteInlineResult.Unavailable
        val pasted = text.trim()
        if (pasted.isEmpty() || attachment(attachmentId) == null) return PasteInlineResult.Unavailable
        val current = draft.text
        if (!canUnwrapPastedTextInline(pasted, currentDraftChars = current.length)) return PasteInlineResult.ExceedsInputLimit
        controller.setText(draft.requestId, if (current.isBlank()) pasted else "$current\n\n$pasted")
        controller.removeAttachment(draft.requestId, attachmentId)
        return PasteInlineResult.Pasted
    }

    override fun removeFromDraft(attachmentId: String) {
        val draft = draft()?.takeUnless { it.submitting } ?: return
        controller.removeAttachment(draft.requestId, attachmentId)
    }

    override val draftTarget: AttachmentDraftTarget? =
        requestId?.let { id -> AttachmentTarget(id) }

    /** Adds a file of a ZIP to the same draft, under the limits the file picker applies. */
    private inner class AttachmentTarget(private val requestId: String) : AttachmentDraftTarget {
        override suspend fun addFile(name: String, mimeType: String, bytes: ByteArray): String? {
            val draft = store.all.value[requestId]?.takeUnless { it.submitting }
                ?: return app.getString(R.string.b22_draft_not_open)
            val environment = draft.project?.environmentId.orEmpty()
            val upload = coreClient.newTaskCatalog.value.environments
                .firstOrNull { it.environmentId == environment }?.fleet?.transportEnvironmentId ?: environment
            val capability = (coreClient.getComposerFileAttachmentCapability(upload) as? CoreValueResult.Success)?.value
            val file = newDraftFile(name)
            val candidate = CandidateAttachmentInput(
                id = "att-zip-${UUID.randomUUID()}",
                name = draftFileName(name),
                uriString = Uri.fromFile(file).toString(),
                mimeType = mimeType,
                sizeBytes = bytes.size.toLong(),
            )
            // A machine that takes no files still takes images, as the photo picker does.
            val outcome = if (isImageMimeOrExtension(candidate.name, mimeType) && bytes.size in 1..COMPOSER_MAX_IMAGE_BYTES) {
                validatePickedMediaCandidates(draft.attachments.size, maxVideoBytes = null, listOf(candidate))
            } else {
                val maxFileBytes = capability?.takeIf { it.supported && it.attachmentUploadsEnabled }?.maxUploadBytes
                validatePickedFileCandidates(draft.attachments.size, maxFileBytes, listOf(candidate))
            }
            outcome.error?.let { return it.resolve(app.resources) }
            var added = false
            try {
                withContext(io) {
                    requireNotNull(file.parentFile).mkdirs()
                    file.writeBytes(bytes)
                }
                // Another file can have taken the last place, or the task can have been sent, while this one was written.
                if (store.all.value[requestId]?.submitting != false) return app.getString(R.string.b22_draft_not_open)
                added = controller.addAttachments(requestId, outcome.accepted) == 0
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: java.io.IOException) {
                return app.getString(R.string.b22_draft_file_unavailable)
            } finally {
                if (!added) file.delete()
            }
            return if (added) null else maxAttachmentsError(forFiles = true).resolve(app.resources)
        }
    }

    /** In the folder of New Task copies, so a file no draft uses any more is deleted with them. */
    private fun newDraftFile(name: String): File {
        val extension = name.substringAfterLast('.', "").filter { it.isLetterOrDigit() && it.code < 128 }.take(MAX_EXTENSION_LENGTH)
        return File(File(app.noBackupFilesDir, DRAFT_COPIES), UUID.randomUUID().toString() + if (extension.isEmpty()) "" else ".$extension")
    }

    /** The entry's file name without its folders. A host refuses names over 255 characters. */
    private fun draftFileName(path: String): String {
        val name = File(path).name.ifBlank { "file" }
        if (name.length <= MAX_NAME_LENGTH) return name
        val extension = name.substringAfterLast('.', "").takeIf { it.length in 1..MAX_EXTENSION_LENGTH }?.let { ".$it" }.orEmpty()
        return name.take(MAX_NAME_LENGTH - extension.length) + extension
    }

    companion object {
        /** The folder `DurableAttachmentCopies` keeps New Task copies in and sweeps. */
        internal const val DRAFT_COPIES = "shared-attachments/new-task"
        private const val READ_CHUNK_BYTES = 64 * 1024
        private const val MAX_NAME_LENGTH = 255
        private const val MAX_EXTENSION_LENGTH = 10
    }
}
