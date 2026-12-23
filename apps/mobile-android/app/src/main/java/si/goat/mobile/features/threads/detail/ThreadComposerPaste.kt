package si.goat.mobile.features.threads.detail

import android.content.Context
import android.net.Uri
import android.provider.OpenableColumns
import java.io.File
import java.util.UUID
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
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
                uris.map(::copyImage)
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
                    // One byte over the limit is enough for the size check to refuse it.
                    while (total <= COMPOSER_MAX_IMAGE_BYTES) {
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
        }.getOrNull() ?: return
        stalePasteCopies(directory, references, System.currentTimeMillis()).forEach { it.delete() }
    }

    internal companion object {
        const val DIRECTORY_NAME = "composer-paste"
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
