package si.goat.mobile.core.media

import android.net.Uri
import java.io.ByteArrayOutputStream
import java.io.InputStream
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONObject
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.attach.COMPOSER_MAX_FILE_BYTES
import si.goat.mobile.features.threads.attach.COMPOSER_MAX_IMAGE_BYTES
import si.goat.mobile.features.threads.attach.ComposerImageConversion
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.ffi.LivePenHttp
import si.goat.mobile.features.bots.string

/** Uploads a normal-message attachment; the returned object is the host's send_input value. */
internal class LiveAttachmentUpload(
    private val openContent: (Uri) -> InputStream?,
    private val sign: suspend (String, String, JSONObject, Pair<String, String>?) -> JSONObject,
    private val upload: suspend (String, String, String, ByteArray) -> HttpResult,
    private val onUploaded: (environmentId: String, threadId: String, attachmentId: String, name: String, mimeType: String, bytes: ByteArray) -> Unit = { _, _, _, _, _, _ -> },
) {
    constructor(
        openContent: (Uri) -> InputStream?,
        sign: suspend (String, String, JSONObject) -> JSONObject,
        upload: suspend (String, String, String, ByteArray) -> HttpResult,
    ) : this(
        openContent = openContent,
        sign = { envId, threadId, req, _ -> sign(envId, threadId, req) },
        upload = upload,
    )

    data class HttpResult(val status: Int, val body: String)

    suspend fun upload(
        environmentId: String,
        threadId: String,
        attachment: ComposerAttachment,
        remoteMachine: Pair<String, String>? = null,
    ): JSONObject {
        try {
            val uri = Uri.parse(attachment.uriString ?: error("missing content"))
            require(uri.scheme == "content" || uri.scheme == "file")
            val sourceName = attachment.name.trim()
            val sourceMime = uploadMimeType(sourceName, attachment.mimeType)
            require(sourceName.isNotEmpty() && sourceName.length <= 255 && sourceMime.length <= 100)
            val source = withContext(Dispatchers.IO) {
                val stream = openContent(uri) ?: error("missing content")
                stream.use {
                    val out = ByteArrayOutputStream()
                    val buffer = ByteArray(8192)
                    while (true) {
                        val count = it.read(buffer)
                        if (count < 0) break
                        require(count <= COMPOSER_MAX_FILE_BYTES - out.size())
                        out.write(buffer, 0, count)
                    }
                    out.toByteArray()
                }
            }
            require(source.isNotEmpty())
            val payload = withContext(Dispatchers.Default) { payloadFor(sourceName, sourceMime, attachment.kind, source) }
            val (name, mime, bytes) = payload
            val type = if (payload.isImage) "image" else "file"
            val request = JSONObject().put("type", type).put("name", name).put("mimeType", mime).put("sizeBytes", bytes.size)
            val signed = sign(environmentId, threadId, request, remoteMachine)
            val id = requireNotNull(signed.string("attachmentId"))
            val path = requireNotNull(signed.string("relativeUrl"))
            require(id.isNotBlank() && id.length <= 256 && path.length <= 4096)
            val prefix = "/api/attachments/upload/"
            require(path.startsWith(prefix))
            val token = path.removePrefix(prefix)
            require(token.isNotEmpty() && token != "." && token != ".." && token.all { it in 'a'..'z' || it in 'A'..'Z' || it in '0'..'9' || it == '_' || it == '-' || it == '.' })
            val response = upload(environmentId, path, mime, bytes)
            require(response.status == 200)
            val result = JSONObject(response.body)
            require(result.string("id") == id && result.string("type") == type && result.string("name") == name)
            require(result.string("mimeType") == mime && result.getLong("sizeBytes") == bytes.size.toLong())
            val blob = result.getJSONObject("blob")
            require(blob.getString("path").isNotBlank() && blob.getLong("sizeBytes") == bytes.size.toLong())
            onUploaded(environmentId, threadId, id, name, mime, bytes)
            return request.put("id", id).put("blob", JSONObject()
                .put("path", requireNotNull(blob.string("path"))).put("sizeBytes", bytes.size))
        } catch (e: CancellationException) {
            throw e
        } catch (_: Exception) {
            throw IllegalStateException("Attachment upload failed.")
        }
    }
}

/** What goes to the computer for one attachment. */
private data class UploadPayload(val name: String, val mime: String, val bytes: ByteArray, val isImage: Boolean)

/**
 * The host takes GIF, JPEG, PNG and WebP up to 10 MB as images (goat2-contracts AttachmentImageMimeType) and anything up to
 * 50 MB as a file. A HEIC photo and a picture over 10 MB become a JPEG first, whatever way they came in. Everything else goes as
 * a file: SVG, BMP, TIFF, AVIF, documents, a large picture chosen as a file, a large animation, and a photo this phone cannot decode.
 */
private fun payloadFor(name: String, mime: String, kind: AttachmentKind, bytes: ByteArray): UploadPayload {
    val readable = mime in setOf("image/gif", "image/jpeg", "image/png", "image/webp")
    val fits = bytes.size <= COMPOSER_MAX_IMAGE_BYTES
    if (readable && fits) return UploadPayload(name, mime, bytes, isImage = true)
    val converts = ComposerImageConversion.isHeic(name, mime) ||
        (readable && kind == AttachmentKind.IMAGE && !ComposerImageConversion.canBeAnimated(name, mime))
    val jpeg = if (converts) ComposerImageConversion.toJpeg(bytes) else null
    return if (jpeg == null) UploadPayload(name, mime, bytes, isImage = false)
    else UploadPayload(ComposerImageConversion.jpegName(name), "image/jpeg", jpeg, isImage = true)
}

/** The type another app named, or the one the name stands for when it named none. */
private fun uploadMimeType(name: String, named: String?): String {
    val type = named?.trim().orEmpty().lowercase()
    if (type == "image/jpg") return "image/jpeg"
    if (type.isNotEmpty() && '*' !in type) return type
    return when (name.substringAfterLast('.', "").lowercase()) {
        "png" -> "image/png"
        "jpg", "jpeg" -> "image/jpeg"
        "gif" -> "image/gif"
        "webp" -> "image/webp"
        "heic" -> "image/heic"
        "heif" -> "image/heif"
        "svg" -> "image/svg+xml"
        "bmp" -> "image/bmp"
        "tif", "tiff" -> "image/tiff"
        "avif" -> "image/avif"
        else -> "application/octet-stream"
    }
}

internal fun LiveGoatCoreClientRuntime.attachmentUploader(
    openContent: (Uri) -> InputStream?,
    http: LivePenHttp,
    onUploaded: (environmentId: String, threadId: String, attachmentId: String, name: String, mimeType: String, bytes: ByteArray) -> Unit = { _, _, _, _, _, _ -> },
): (String) -> LiveAttachmentUpload = { socket ->
    LiveAttachmentUpload(
        openContent,
        sign = { id, thread, attachment, remoteMachine ->
            check(resolveAttachedSocket(id)?.socketId == socket)
            // Closed frame `closed_create_attachment_upload_url` accepts only (threadId?, attachment) —
            // never `machine`. For fleet-relayed threads, upload as an unbound draft on the relaying hub
            // (omit both `threadId` and `machine`); the hub forwards the blob when `send_input` arrives with `machine`.
            val params = JSONObject().put("attachment", attachment).apply {
                if (remoteMachine == null && thread.isNotBlank()) put("threadId", thread)
            }
            val result = performCanonicalRpc(id, "create_attachment_upload_url", params, java.util.UUID.randomUUID().toString())
            check(result is CoreValueResult.Success)
            JSONObject(result.value).getJSONObject("attachmentUpload")
        },
        upload = { id, path, mime, bytes ->
            val (status, body) = http.post(id, path, mime, bytes, socket)
            LiveAttachmentUpload.HttpResult(status, body)
        },
        onUploaded = onUploaded,
    )
}
