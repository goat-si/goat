package si.goat.mobile.features.threads.detail

import si.goat.mobile.features.threads.attach.validatePickedFileCandidates
import si.goat.mobile.features.threads.attach.ComposerImageConversion
import si.goat.mobile.features.adaptive.AdaptiveDropPayload
import si.goat.mobile.features.adaptive.AdaptiveConsumedDrop
import si.goat.mobile.R
import java.io.OutputStream
import java.io.InputStream
import android.content.Context
import android.net.Uri
import android.provider.OpenableColumns
import java.io.File
import java.util.UUID
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import si.goat.mobile.core.rpc.OutboxReadMemory
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.secrets.ComposerPasteRoute
import si.goat.mobile.features.secrets.PendingComposerSecretsStore
import si.goat.mobile.features.threads.attach.COMPOSER_MAX_IMAGE_BYTES
import si.goat.mobile.features.threads.attach.CandidateAttachmentInput
import si.goat.mobile.features.threads.attach.maxAttachmentsError
import si.goat.mobile.features.threads.attach.resolve
import si.goat.mobile.features.threads.attach.validatePickedMediaCandidates
import si.goat.mobile.features.threads.resolveLiveThreadRuntime

/**
 * Attaches pasted images to the thread draft.
 *
 * A clipboard or keyboard URI can only be read for a short time, often not after the app restarts, so each image is
 * copied into private storage first. The draft and the offline outbox then point at the copy.
 */
internal class ThreadComposerPasteController(
    private val context: Context,
    private val coreClient: GoatCoreClient,
    private val viewModel: ThreadViewModel,
    private val scope: CoroutineScope,
) {
    private val directory = File(context.noBackupFilesDir, DIRECTORY_NAME)

    /**
     * Keeps pasted keys out of the draft. Insert the pasted text as it is only for [ComposerPasteRoute.PlainText]. [threadKey] comes
     * from `secretThreadKey`.
     */
    fun pasteText(threadKey: String, text: String): ComposerPasteRoute = PendingComposerSecretsStore.shared.routePaste(threadKey, text)

    fun paste(uris: List<Uri>) {
        if (uris.isEmpty()) return
        scope.launch {
            val candidates = withContext(Dispatchers.IO) {
                deleteStaleCopies()
                uris.map { fitted(copyImage(it)) }
            }
            if (!viewModel.uiState.value.hasSnapshot) {
                deleteCopies(candidates)
                viewModel.showFeedback(ThreadComposerPasteCopy.notReady())
                return@launch
            }
            val outcome = validatePickedMediaCandidates(
                existingCount = viewModel.uiState.value.attachments.size,
                maxVideoBytes = null,
                candidates = candidates,
            )
            val overflow = if (outcome.accepted.isEmpty()) 0 else viewModel.addAttachments(outcome.accepted)
            val kept = outcome.accepted.dropLast(overflow).mapTo(HashSet()) { it.uriString }
            deleteCopies(candidates.filterNot { it.uriString in kept })
            val error = outcome.error ?: if (overflow > 0) maxAttachmentsError(forFiles = false) else null
            error?.let { viewModel.showFeedback(it.resolve(context.resources)) }
        }
    }

    private fun copyImage(uri: Uri): CandidateAttachmentInput {
        val id = UUID.randomUUID().toString()
        val copy = File(directory, id)
        val copied = runCatching {
            directory.mkdirs()
            context.contentResolver.openInputStream(uri)?.use { input ->
                copy.outputStream().use { output ->
                    val buffer = ByteArray(16 * 1024)
                    var total = 0L
                    // A larger picture is made smaller afterwards ([fitted]). Past this size it is refused.
                    while (total <= MAX_SOURCE_BYTES) {
                        val read = input.read(buffer)
                        if (read < 0) break
                        output.write(buffer, 0, read)
                        total += read
                    }
                }
                true
            } ?: false
        }.getOrDefault(false)
        val mimeType = if (copied) sniffImageMimeType(copy) else null
        return CandidateAttachmentInput(
            id = "att-paste-$id",
            name = displayName(uri, mimeType),
            uriString = Uri.fromFile(copy).toString(),
            mimeType = mimeType,
            sizeBytes = copy.length(),
            isImage = !copied || mimeType != null,
            unreadable = !copied,
        )
    }

    /** Pictures over the limit, and HEIC, become a JPEG that fits, as picked ones do. */
    private fun fitted(copy: CandidateAttachmentInput): CandidateAttachmentInput {
        if (copy.sizeBytes > MAX_SOURCE_BYTES) return copy
        val fit = ComposerImageConversion.fit(context, Uri.parse(copy.uriString), copy, resize = true)
        if (fit.uriString != copy.uriString) deleteCopies(listOf(copy))
        return fit
    }

    /**
     * Attaches what was dropped on the thread. The app may read dropped files only until [AdaptiveConsumedDrop.release], so
     * they are copied first.
     */
    suspend fun attachDropped(drop: AdaptiveConsumedDrop, maxFileBytes: Long?) {
        val files = drop.result.accepted.filterIsInstance<AdaptiveDropPayload.Attachment>()
        val copies = try {
            withContext(Dispatchers.IO) { files.map { file -> copyDropped(file, maxFileBytes) } }
        } finally {
            drop.release()
        }
        val texts = drop.result.accepted.filterIsInstance<AdaptiveDropPayload.TextSnippet>().map { it.text }
        if (texts.isNotEmpty()) {
            viewModel.updateDraftText((listOf(viewModel.currentDraft().draftText.trimEnd()) + texts).filter { it.isNotBlank() }.joinToString("\n"))
        }
        val (images, others) = copies.partition { it.isImage }
        var error = if (drop.result.hasRejected) context.getString(R.string.b25_drop_refused, drop.result.rejected.joinToString { it.label }) else null
        for ((group, isFiles) in listOf(images to false, others to true)) {
            if (group.isEmpty()) continue
            val existing = viewModel.currentDraft().attachments.size
            val outcome = if (isFiles) validatePickedFileCandidates(existing, maxFileBytes, group) else validatePickedMediaCandidates(existing, null, group)
            val overflow = if (outcome.accepted.isEmpty()) 0 else viewModel.addAttachments(outcome.accepted)
            val kept = outcome.accepted.dropLast(overflow).mapTo(HashSet()) { it.uriString }
            deleteCopies(group.filterNot { it.uriString in kept })
            (outcome.error ?: if (overflow > 0) maxAttachmentsError(forFiles = isFiles) else null)?.let { error = it.resolve(context.resources) }
        }
        error?.let(viewModel::showFeedback)
    }

    private fun copyDropped(file: AdaptiveDropPayload.Attachment, maxFileBytes: Long?): CandidateAttachmentInput {
        val uri = Uri.parse(file.uriString)
        if (file.isImage) return fitted(copyImage(uri)).let { if (it.unreadable) it else it.copy(name = if (it.mimeType == "image/jpeg") it.name else file.displayName) }
        val id = UUID.randomUUID().toString()
        val copy = File(directory, id)
        val limit = maxFileBytes ?: 0L
        val copied = runCatching {
            directory.mkdirs()
            context.contentResolver.openInputStream(uri)?.use { input -> copy.outputStream().use { input.copyAtMost(it, limit + 1) } } != null
        }.getOrDefault(false)
        return CandidateAttachmentInput(
            id = "att-drop-$id", name = file.displayName, uriString = Uri.fromFile(copy).toString(), mimeType = file.mimeType,
            sizeBytes = copy.length(), isVideo = false, isImage = false, unreadable = !copied,
        )
    }

    private fun InputStream.copyAtMost(out: OutputStream, limit: Long): Long {
        val buffer = ByteArray(16 * 1024)
        var total = 0L
        while (total < limit) {
            val read = read(buffer, 0, minOf(buffer.size.toLong(), limit - total).toInt())
            if (read < 0) break
            out.write(buffer, 0, read)
            total += read
        }
        return total
    }

    private fun displayName(uri: Uri, mimeType: String?): String {
        val given = runCatching {
            context.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { cursor ->
                if (cursor.moveToFirst()) cursor.getString(0)?.trim() else null
            }
        }.getOrNull()?.takeIf { it.isNotEmpty() }
        val extension = mimeType?.substringAfter('/')?.replace("jpeg", "jpg") ?: return given ?: "clipboard"
        return given ?: "pasted-image.$extension"
    }

    private fun deleteCopies(candidates: List<CandidateAttachmentInput>) = candidates.forEach { candidate ->
        Uri.parse(candidate.uriString).path?.let { File(it).delete() }
    }

    /** Deletes old copies that no saved draft and no waiting message uses. Without the outbox nothing is deleted. */
    private fun deleteStaleCopies() {
        val runtime = resolveLiveThreadRuntime(coreClient) ?: return
        val references = runCatching {
            val drafts = context
                .getSharedPreferences(SharedPreferencesThreadDraftPersistence.PREFS_NAME, Context.MODE_PRIVATE)
                .getString(SharedPreferencesThreadDraftPersistence.PREFS_KEY_DRAFTS, null).orEmpty()
            runtime.bridge.listOutboxEntries(null).map { it.payloadJson } + drafts +
                viewModel.uiState.value.attachments.mapNotNull { it.uriString }
        }.getOrNull()?.takeUnless { OutboxReadMemory.lastReadFailed } ?: return
        stalePasteCopies(directory, references, System.currentTimeMillis()).forEach { it.delete() }
    }

    internal companion object {
        const val DIRECTORY_NAME = "composer-paste"
        /** A picture this large still opens on a phone. */
        private const val MAX_SOURCE_BYTES = 64L * 1024 * 1024
    }
}

private const val STALE_COPY_AGE_MS = 7L * 24 * 60 * 60 * 1000

/** Copy names are random UUIDs, so a plain text search in the drafts and payloads finds every reference. */
internal fun stalePasteCopies(directory: File, references: List<String>, nowMs: Long): List<File> =
    directory.listFiles().orEmpty().filter { file ->
        nowMs - file.lastModified() > STALE_COPY_AGE_MS && references.none { file.name in it }
    }

/** The image type from the file's first bytes. Keyboards and browsers often report none, or the wrong one. */
internal fun sniffImageMimeType(file: File): String? {
    val head = ByteArray(12)
    val length = runCatching { file.inputStream().use { it.read(head) } }.getOrDefault(-1)
    if (length < head.size) return null
    fun ascii(from: Int, to: Int) = String(head, from, to - from, Charsets.ISO_8859_1)
    return when {
        head[0] == 0x89.toByte() && ascii(1, 4) == "PNG" -> "image/png"
        head[0] == 0xFF.toByte() && head[1] == 0xD8.toByte() && head[2] == 0xFF.toByte() -> "image/jpeg"
        ascii(0, 4) == "GIF8" -> "image/gif"
        ascii(0, 4) == "RIFF" && ascii(8, 12) == "WEBP" -> "image/webp"
        ascii(4, 8) == "ftyp" && ascii(8, 12) in setOf("heic", "heix", "hevc") -> "image/heic"
        ascii(4, 8) == "ftyp" && ascii(8, 12) in setOf("mif1", "msf1") -> "image/heif"
        else -> null
    }
}

internal object ThreadComposerPasteCopy {
    fun notReady(ko: Boolean = ComposerCopy.isKorean()): String =
        if (ko) "스레드를 불러온 후 이미지를 붙여넣어 주세요." else "Wait for the thread to load, then paste the image again."
}
