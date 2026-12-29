package si.goat.mobile.core.media

import android.net.Uri
import java.io.File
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

private const val STREAM_CHUNK_BYTES = 64 * 1024

/**
 * Uploads a normal-message attachment; the returned object is the host's send_input value.
 * Streams content in 64 KB chunks to a temporary file and dispatches via `sourcePath` file streaming
 * so 50 MB attachments never buffer full payloads (~150 MB peak) on the JVM heap.
 */
internal class LiveAttachmentUpload private constructor(
    private val openContent: (Uri) -> InputStream?,
    private val sign: suspend (String, String, JSONObject, Pair<String, String>?) -> JSONObject,
    private val uploadFile: suspend (String, String, String, File) -> HttpResult,
    private val onUploaded: (environmentId: String, threadId: String, attachmentId: String, name: String, mimeType: String, bytes: ByteArray) -> Unit = { _, _, _, _, _, _ -> },
    private val tempDirProvider: () -> File? = { null },
) {
    constructor(
        openContent: (Uri) -> InputStream?,
        sign: suspend (String, String, JSONObject, Pair<String, String>?) -> JSONObject,
        upload: suspend (String, String, String, ByteArray) -> HttpResult,
        onUploaded: (environmentId: String, threadId: String, attachmentId: String, name: String, mimeType: String, bytes: ByteArray) -> Unit = { _, _, _, _, _, _ -> },
    ) : this(
        openContent = openContent,
        sign = sign,
        uploadFile = { envId, path, mime, file -> upload(envId, path, mime, file.readBytes()) },
        onUploaded = onUploaded,
    )

    constructor(
        openContent: (Uri) -> InputStream?,
        sign: suspend (String, String, JSONObject) -> JSONObject,
        upload: suspend (String, String, String, ByteArray) -> HttpResult,
    ) : this(
        openContent = openContent,
        sign = { envId, threadId, req, _ -> sign(envId, threadId, req) },
        upload = upload,
    )

    companion object {
        internal fun streaming(
            openContent: (Uri) -> InputStream?,
            sign: suspend (String, String, JSONObject, Pair<String, String>?) -> JSONObject,
            uploadFile: suspend (String, String, String, File) -> HttpResult,
            onUploaded: (environmentId: String, threadId: String, attachmentId: String, name: String, mimeType: String, bytes: ByteArray) -> Unit = { _, _, _, _, _, _ -> },
            tempDirProvider: () -> File? = { null },
        ): LiveAttachmentUpload = LiveAttachmentUpload(
            openContent = openContent,
            sign = sign,
            uploadFile = uploadFile,
            onUploaded = onUploaded,
            tempDirProvider = tempDirProvider,
        )
    }

    data class HttpResult(val status: Int, val body: String)

    suspend fun upload(
        environmentId: String,
        threadId: String,
        attachment: ComposerAttachment,
        remoteMachine: Pair<String, String>? = null,
    ): JSONObject {
        val tempFiles = ArrayList<File>(2)
        try {
            val uri = Uri.parse(attachment.uriString ?: error("missing content"))
            require(uri.scheme == "content" || uri.scheme == "file")
            val sourceName = attachment.name.trim()
            val sourceMime = uploadMimeType(sourceName, attachment.mimeType)
            require(sourceName.isNotEmpty() && sourceName.length <= 255 && sourceMime.length <= 100)
            val (stagedFile, stagedSize) = withContext(Dispatchers.IO) {
                val stream = openContent(uri) ?: error("missing content")
                val target = createTempUploadFile()
                tempFiles.add(target)
                var total = 0L
                stream.use { input ->
                    target.outputStream().use { out ->
                        val buffer = ByteArray(STREAM_CHUNK_BYTES)
                        while (true) {
                            val count = input.read(buffer)
                            if (count < 0) break
                            require(count.toLong() <= COMPOSER_MAX_FILE_BYTES - total)
                            out.write(buffer, 0, count)
                            total += count.toLong()
                        }
                    }
                }
                require(total > 0L)
                target to total
            }
            val payload = withContext(Dispatchers.Default) {
                payloadForFile(sourceName, sourceMime, attachment.kind, stagedFile, stagedSize) { createTempUploadFile().also(tempFiles::add) }
            }
            val type = if (payload.isImage) "image" else "file"
            val request = JSONObject()
                .put("type", type)
                .put("name", payload.name)
                .put("mimeType", payload.mime)
                .put("sizeBytes", payload.sizeBytes)
            val signed = sign(environmentId, threadId, request, remoteMachine)
            val id = requireNotNull(signed.string("attachmentId"))
            val path = requireNotNull(signed.string("relativeUrl"))
            require(id.isNotBlank() && id.length <= 256 && path.length <= 4096)
            val prefix = "/api/attachments/upload/"
            require(path.startsWith(prefix))
            val token = path.removePrefix(prefix)
            require(token.isNotEmpty() && token != "." && token != ".." && token.all { it in 'a'..'z' || it in 'A'..'Z' || it in '0'..'9' || it == '_' || it == '-' || it == '.' })
            val response = uploadFile(environmentId, path, payload.mime, payload.file)
            require(response.status == 200)
            val result = JSONObject(response.body)
            require(result.string("id") == id && result.string("type") == type && result.string("name") == payload.name)
            require(result.string("mimeType") == payload.mime && result.getLong("sizeBytes") == payload.sizeBytes)
            val blob = result.getJSONObject("blob")
            require(blob.getString("path").isNotBlank() && blob.getLong("sizeBytes") == payload.sizeBytes)
            val previewBytes = payload.previewBytes ?: if (payload.isImage && payload.sizeBytes <= COMPOSER_MAX_IMAGE_BYTES) {
                withContext(Dispatchers.IO) { payload.file.readBytes() }
            } else {
                ByteArray(0)
            }
            onUploaded(environmentId, threadId, id, payload.name, payload.mime, previewBytes)
            return request.put("id", id).put(
                "blob",
                JSONObject().put("path", requireNotNull(blob.string("path"))).put("sizeBytes", payload.sizeBytes),
            )
        } catch (e: CancellationException) {
            throw e
        } catch (_: Exception) {
            throw IllegalStateException("Attachment upload failed.")
        } finally {
            for (file in tempFiles) {
                runCatching { file.delete() }
            }
        }
    }

    private fun createTempUploadFile(): File {
        val dir = tempDirProvider()?.takeIf { it.isDirectory || it.mkdirs() }
        return if (dir != null) File.createTempFile("goat-upload-", ".bin", dir)
        else File.createTempFile("goat-upload-", ".bin")
    }
}

/** What goes to the computer for one attachment, backed by a streamed file on disk. */
private data class StreamedUploadPayload(
    val name: String,
    val mime: String,
    val file: File,
    val sizeBytes: Long,
    val isImage: Boolean,
    val previewBytes: ByteArray? = null,
)

/**
 * The host takes GIF, JPEG, PNG and WebP up to 10 MB as images (goat2-contracts AttachmentImageMimeType) and anything up to
 * 50 MB as a file. A HEIC photo and a picture over 10 MB become a JPEG first, whatever way they came in. Everything else goes as
 * a file: SVG, BMP, TIFF, AVIF, documents, a large picture chosen as a file, a large animation, and a photo this phone cannot decode.
 */
private fun payloadForFile(
    name: String,
    mime: String,
    kind: AttachmentKind,
    sourceFile: File,
    sizeBytes: Long,
    allocateTempFile: () -> File,
): StreamedUploadPayload {
    val readable = mime in setOf("image/gif", "image/jpeg", "image/png", "image/webp")
    val fits = sizeBytes <= COMPOSER_MAX_IMAGE_BYTES
    if (readable && fits) {
        return StreamedUploadPayload(name, mime, sourceFile, sizeBytes, isImage = true)
    }
    val converts = ComposerImageConversion.isHeic(name, mime) ||
        (readable && kind == AttachmentKind.IMAGE && !ComposerImageConversion.canBeAnimated(name, mime))
    val jpeg = if (converts) ComposerImageConversion.toJpeg(sourceFile) else null
    if (jpeg == null) {
        return StreamedUploadPayload(name, mime, sourceFile, sizeBytes, isImage = false)
    }
    val convertedFile = allocateTempFile()
    convertedFile.writeBytes(jpeg)
    return StreamedUploadPayload(
        name = ComposerImageConversion.jpegName(name),
        mime = "image/jpeg",
        file = convertedFile,
        sizeBytes = jpeg.size.toLong(),
        isImage = true,
        previewBytes = jpeg,
    )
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
    LiveAttachmentUpload.streaming(
        openContent = openContent,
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
        uploadFile = { id, path, mime, file ->
            val (status, body) = http.postFile(id, path, mime, file, socket)
            LiveAttachmentUpload.HttpResult(status, body)
        },
        onUploaded = onUploaded,
    )
}
