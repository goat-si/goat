package si.goat.mobile.features.devtools.diff

import si.goat.mobile.features.threads.attach.platformPickImagesMaxLimit
import si.goat.mobile.features.threads.attach.DynamicPickVisualMediaInput
import si.goat.mobile.features.threads.attach.DynamicPickVisualMediaContract
import kotlinx.coroutines.withContext
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.launch
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.CoroutineScope
import androidx.compose.ui.platform.LocalContext
import androidx.compose.runtime.setValue
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.remember
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.Stable
import androidx.compose.runtime.SideEffect
import androidx.compose.material.icons.rounded.Add
import androidx.activity.result.contract.ActivityResultContracts
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.compose.rememberLauncherForActivityResult
import android.content.ClipboardManager
import android.content.Context
import android.net.Uri
import androidx.compose.foundation.layout.size
import androidx.compose.runtime.Composable
import androidx.compose.ui.draw.clip
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.InputStream
import java.util.UUID
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.features.threads.attach.ComposerImageConversion

/** Pasted image attached to a review comment (mirrors iOS `ThreadReviewCommentImageAttachment`). */
data class ReviewCommentImageAttachment(
    val id: String = "rc-img-${UUID.randomUUID()}",
    val filename: String,
    val mimeType: String,
    val bytes: ByteArray,
    val uriString: String? = null,
) {
    val sizeLabel: String
        get() = when {
            bytes.size >= 1_048_576 -> String.format("%.1f MB", bytes.size / 1_048_576.0)
            bytes.size >= 1_024 -> String.format("%.1f KB", bytes.size / 1_024.0)
            else -> "${bytes.size} B"
        }

    override fun equals(other: Any?): Boolean {
        if (this === other) return true
        if (other !is ReviewCommentImageAttachment) return false
        return id == other.id && filename == other.filename && mimeType == other.mimeType &&
            uriString == other.uriString && bytes.contentEquals(other.bytes)
    }

    override fun hashCode(): Int {
        var result = id.hashCode()
        result = 31 * result + filename.hashCode()
        result = 31 * result + mimeType.hashCode()
        result = 31 * result + bytes.contentHashCode()
        result = 31 * result + (uriString?.hashCode() ?: 0)
        return result
    }
}

data class ReviewCommentPasteResult(
    val attachments: List<ReviewCommentImageAttachment>,
    val errorMessage: String? = null,
)

/**
 * Pure image-format validation and clipboard paste normalization for review comments (S2-P2-3,
 * 1:1 parity with iOS `ThreadReviewCommentViewModel.swift`).
 */
object ReviewCommentPasteLogic {
    const val MAX_ATTACHMENTS = 100
    const val MAX_IMAGE_BYTES = 10 * 1024 * 1024

    fun detectImageFormat(bytes: ByteArray): Pair<String, String>? {
        if (bytes.size >= 4 &&
            bytes[0] == 0x89.toByte() && bytes[1] == 0x50.toByte() &&
            bytes[2] == 0x4E.toByte() && bytes[3] == 0x47.toByte()
        ) {
            return "image/png" to "png"
        }
        if (bytes.size >= 3 &&
            bytes[0] == 0xFF.toByte() && bytes[1] == 0xD8.toByte() && bytes[2] == 0xFF.toByte()
        ) {
            return "image/jpeg" to "jpg"
        }
        if (bytes.size >= 4 &&
            bytes[0] == 0x47.toByte() && bytes[1] == 0x49.toByte() &&
            bytes[2] == 0x46.toByte() && bytes[3] == 0x38.toByte()
        ) {
            return "image/gif" to "gif"
        }
        if (bytes.size >= 12 &&
            bytes[0] == 0x52.toByte() && bytes[1] == 0x49.toByte() &&
            bytes[2] == 0x46.toByte() && bytes[3] == 0x46.toByte() &&
            bytes[8] == 0x57.toByte() && bytes[9] == 0x45.toByte() &&
            bytes[10] == 0x42.toByte() && bytes[11] == 0x50.toByte()
        ) {
            return "image/webp" to "webp"
        }
        return null
    }

    fun pasteImages(
        existing: List<ReviewCommentImageAttachment>,
        payloads: List<ByteArray>,
        namePrefix: String = "pasted-image",
        uriFactory: ((filename: String, bytes: ByteArray) -> String?)? = null,
    ): ReviewCommentPasteResult {
        if (payloads.isEmpty()) {
            return ReviewCommentPasteResult(existing, "No image on clipboard.")
        }
        val next = existing.toMutableList()
        var error: String? = null
        var addedAny = false
        var skippedUnsupported = false
        for (raw in payloads) {
            if (raw.isEmpty()) continue
            val detected = detectImageFormat(raw)
            if (detected == null) {
                skippedUnsupported = true
                continue
            }
            val (mimeType, ext) = detected
            val filename = "$namePrefix-${next.size + 1}.$ext"
            if (raw.size > MAX_IMAGE_BYTES) {
                error = "$filename exceeds the 10 MB image limit."
                continue
            }
            if (next.size >= MAX_ATTACHMENTS) {
                error = "You can attach up to $MAX_ATTACHMENTS files per comment."
                break
            }
            val uri = if (uriFactory != null) {
                uriFactory.invoke(filename, raw) ?: run {
                    error = "Could not save the image."
                    continue
                }
            } else {
                null
            }
            next.add(
                ReviewCommentImageAttachment(
                    filename = filename,
                    mimeType = mimeType,
                    bytes = raw,
                    uriString = uri,
                ),
            )
            addedAny = true
        }
        if (!addedAny && error == null) {
            error = if (skippedUnsupported) "Unsupported image format." else "Could not paste image."
        }
        return ReviewCommentPasteResult(next, error)
    }

    internal fun readBoundedBytes(stream: InputStream, maxBytes: Int = MAX_IMAGE_BYTES + 1): ByteArray {
        val out = ByteArrayOutputStream()
        val buf = ByteArray(16 * 1024)
        var remaining = maxBytes
        while (remaining > 0) {
            val read = stream.read(buf, 0, minOf(buf.size, remaining))
            if (read <= 0) break
            out.write(buf, 0, read)
            remaining -= read
        }
        return out.toByteArray()
    }

    fun readClipboardImagePayloads(context: Context): List<ByteArray> {
        val manager = context.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager ?: return emptyList()
        val clip = runCatching { manager.primaryClip }.getOrNull() ?: return emptyList()
        val uris = (0 until clip.itemCount).mapNotNull { clip.getItemAt(it)?.uri }.filter { uri ->
            // An address this app may not ask about is left out when it cannot be read either.
            val mime = runCatching { context.contentResolver.getType(uri) }.getOrNull().orEmpty()
            mime.isEmpty() || mime.startsWith("image/", ignoreCase = true)
        }
        return readImagePayloads(context, uris)
    }

    /** The bytes behind [uris], bounded to just over the size limit; one that cannot be read is left out. */
    fun readImagePayloads(context: Context, uris: List<Uri>): List<ByteArray> = uris.mapNotNull { uri ->
        runCatching { context.contentResolver.openInputStream(uri)?.use { readBoundedBytes(it, MAX_IMAGE_BYTES + 1) } }
            .getOrNull()?.takeIf { it.isNotEmpty() }?.let { fitted(context, uri, it) }
    }

    /**
     * A photo over the limit made smaller, and one in HEIC, as a JPEG (RN fitComposerImage). An animation would lose all but its
     * first picture, so it stays as it is, like a photo this phone cannot decode.
     */
    private fun fitted(context: Context, uri: Uri, start: ByteArray): ByteArray {
        val type = detectImageFormat(start)?.first
        val tooLarge = start.size > MAX_IMAGE_BYTES && (type == "image/jpeg" || type == "image/png")
        val heic = type == null && ComposerImageConversion.isHeic(uri.lastPathSegment.orEmpty(), context.contentResolver.getType(uri))
        return if (tooLarge || heic) ComposerImageConversion.toJpeg(context, uri) ?: start else start
    }

    fun persistTempImage(context: Context, filename: String, bytes: ByteArray): String? = runCatching {
        val dir = File(context.cacheDir, ReviewPastedImageCache.FOLDER).apply { mkdirs() }
        val file = File(dir, "${UUID.randomUUID()}-$filename")
        file.writeBytes(bytes)
        Uri.fromFile(file).toString()
    }.getOrNull()
}

/** The images of the comment being written, with the ways to add one: the clipboard and the photo picker. */
@Stable
internal class ReviewCommentImages(
    private val context: Context,
    private val scope: CoroutineScope,
    /** Removes old image files nothing uses, with the images of the comment being written. */
    private val pruneFiles: (List<ReviewCommentImageAttachment>) -> Unit,
) {
    var attachments by mutableStateOf<List<ReviewCommentImageAttachment>>(emptyList())
        private set
    var errorMessage by mutableStateOf<String?>(null)
        private set
    private var reading by mutableIntStateOf(0)

    /** An image is still being read; a comment added now would go without it. */
    val isAdding: Boolean get() = reading > 0
    internal var launchPicker: (Int) -> Unit = {}
    private var adding = Mutex()
    private var comment = 0

    fun paste() = add("pasted-image") { ReviewCommentPasteLogic.readClipboardImagePayloads(context) to null }

    /** RN "Add image" (ReviewCommentComposerSheet.tsx:356-360). */
    fun pick() {
        val room = minOf(platformPickImagesMaxLimit(), ReviewCommentPasteLogic.MAX_ATTACHMENTS - attachments.size)
        if (room <= 0) {
            errorMessage = "You can attach up to ${ReviewCommentPasteLogic.MAX_ATTACHMENTS} files per comment."
        } else {
            launchPicker(room)
        }
    }

    internal fun addPicked(uris: List<Uri>) {
        if (uris.isEmpty()) return
        add("image") {
            val payloads = ReviewCommentPasteLogic.readImagePayloads(context, uris)
            val unread = uris.size - payloads.size
            payloads to if (unread > 0) "Could not read $unread of the picked images." else null
        }
    }

    fun remove(id: String) {
        attachments = attachments.filterNot { it.id == id }
        errorMessage = null
    }

    /** Starts an empty comment; an image still being read for the last one is dropped. */
    fun clear() {
        comment++
        adding = Mutex()
        reading = 0
        attachments = emptyList()
        errorMessage = null
    }

    private fun add(namePrefix: String, read: () -> Pair<List<ByteArray>, String?>) {
        val startedFor = comment
        val turn = adding
        reading++
        scope.launch {
            turn.withLock {
                val existing = attachments
                val (result, unread) = withContext(Dispatchers.IO) {
                    pruneFiles(existing)
                    val (payloads, unread) = read()
                    val result = if (payloads.isEmpty() && unread != null) {
                        ReviewCommentPasteResult(existing)
                    } else {
                        ReviewCommentPasteLogic.pasteImages(existing, payloads, namePrefix) { name, bytes ->
                            ReviewCommentPasteLogic.persistTempImage(context, name, bytes)
                        }
                    }
                    result to unread
                }
                if (startedFor != comment) return@withLock
                attachments = attachments + result.attachments.drop(existing.size)
                errorMessage = result.errorMessage ?: unread
            }
        }.invokeOnCompletion { if (startedFor == comment) reading-- }
    }
}

@Composable
internal fun rememberReviewCommentImages(coreClient: GoatCoreClient, draftStore: ThreadDraftStore?): ReviewCommentImages {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val images = remember(context, scope, coreClient, draftStore) {
        ReviewCommentImages(context, scope) { writing ->
            val files = with(DiffReviewCommentDispatcher) { writing.map { it.toComposerAttachment() } }
            ReviewPastedImageCache.prune(context, coreClient, draftStore, files)
        }
    }
    val launcher = rememberLauncherForActivityResult(DynamicPickVisualMediaContract, images::addPicked)
    SideEffect {
        images.launchPicker = { room ->
            launcher.launch(DynamicPickVisualMediaInput(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly), room))
        }
    }
    return images
}
