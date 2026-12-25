package si.goat.mobile.features.richcontent.media

import android.content.Context
import android.net.Uri
import java.io.ByteArrayOutputStream
import java.io.InputStream
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.core.media.HostMediaPayload
import si.goat.mobile.core.media.MessageAttachmentRef
import si.goat.mobile.features.richcontent.RichContentScope

/** The most a message may carry in one file, see COMPOSER_MAX_FILE_BYTES. */
private const val MAX_LOCAL_BYTES = 50 * 1024 * 1024

/** Reads [attachment] from this phone while its message waits here, and from its computer after that. */
internal suspend fun RichContentScope.loadAttachment(context: Context, attachment: MessageAttachmentRef): HostCallResult<HostMediaPayload> =
    attachment.localUri?.let { readLocalAttachment(context, it, attachment) }?.let { HostCallResult.Success(it) }
        ?: host.loadThreadAttachment(environmentId, threadId, attachment.attachmentId).named(attachment.name, attachment.mimeType)

/** The computer serves a file under its id. The message knows the name and type to show, save and open it by. */
internal fun HostCallResult<HostMediaPayload>.named(name: String?, mimeType: String? = null): HostCallResult<HostMediaPayload> {
    val sent = (this as? HostCallResult.Success)?.value ?: return this
    return HostCallResult.Success(
        HostMediaPayload(
            name = name?.takeIf { it.isNotBlank() } ?: sent.name,
            mimeType = mimeType?.takeIf { it.isNotBlank() } ?: sent.mimeType,
            bytes = sent.bytes,
            sourceUrl = sent.sourceUrl,
        ),
    )
}

/** Null when the file is gone, empty or too large. */
private suspend fun readLocalAttachment(context: Context, address: String, attachment: MessageAttachmentRef): HostMediaPayload? = withContext(Dispatchers.IO) {
    val uri = Uri.parse(address)
    if (uri.scheme != "content" && uri.scheme != "file") return@withContext null
    val bytes = runCatching { context.contentResolver.openInputStream(uri)?.use(::readBounded) }.getOrNull()
    bytes?.takeIf { it.isNotEmpty() }?.let { HostMediaPayload(attachment.name, attachment.mimeType.ifBlank { "application/octet-stream" }, it) }
}

private fun readBounded(stream: InputStream): ByteArray? {
    val out = ByteArrayOutputStream()
    val buffer = ByteArray(64 * 1024)
    while (true) {
        val count = stream.read(buffer)
        if (count < 0) return out.toByteArray()
        if (out.size() + count > MAX_LOCAL_BYTES) return null
        out.write(buffer, 0, count)
    }
}

/**
 * Keeps the pictures of a waiting message on screen when its files get their ids from the computer. The pictures are the same and
 * in the same order, so the copy starts with what is drawn already.
 */
internal class LocalTileHandOver {
    private var refs: List<MessageAttachmentRef> = emptyList()
    private var tiles: Map<String, DecodedMedia> = emptyMap()

    fun next(images: List<MessageAttachmentRef>, fresh: MutableMap<String, DecodedMedia>): MutableMap<String, DecodedMedia> {
        if (refs.size == images.size && refs.isNotEmpty() && refs.all { it.localUri != null } && images.none { it.localUri != null }) {
            refs.zip(images).forEach { (local, sent) -> tiles[local.attachmentId]?.takeIf { it !is DecodedMedia.Failed }?.let { fresh[sent.attachmentId] = it } }
        }
        refs = images
        tiles = fresh
        return fresh
    }
}
