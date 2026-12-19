package si.goat.mobile.core

import android.content.ContentResolver
import android.net.Uri
import java.io.ByteArrayOutputStream
import java.io.InputStream
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONObject

/** Uploads a normal-message attachment; the returned object is the host's send_input value. */
internal class LiveAttachmentUpload(
    private val openContent: (Uri) -> InputStream?,
    private val sign: suspend (String, String, JSONObject) -> JSONObject,
    private val upload: suspend (String, String, String, ByteArray) -> HttpResult,
) {
    constructor(
        resolver: ContentResolver,
        sign: suspend (String, String, JSONObject) -> JSONObject,
        upload: suspend (String, String, String, ByteArray) -> HttpResult,
    ) : this({ resolver.openInputStream(it) }, sign, upload)

    data class HttpResult(val status: Int, val body: String)

    suspend fun upload(environmentId: String, threadId: String, attachment: ComposerAttachment): JSONObject {
        try {
            val uri = Uri.parse(attachment.uriString ?: error("missing content"))
            require(uri.scheme == "content")
            val name = attachment.name.trim()
            val mime = attachment.mimeType?.trim().orEmpty()
            require(name.isNotEmpty() && name.length <= 255 && mime.isNotEmpty() && mime.length <= 100)
            val image = attachment.kind == AttachmentKind.IMAGE || mime.startsWith("image/", ignoreCase = true)
            if (image) require(mime in setOf("image/gif", "image/jpeg", "image/png", "image/webp"))
            val max = if (image) 10 * 1024 * 1024 else 50 * 1024 * 1024
            val bytes = withContext(Dispatchers.IO) {
                val stream = openContent(uri) ?: error("missing content")
                stream.use {
                    val out = ByteArrayOutputStream()
                    val buffer = ByteArray(8192)
                    while (true) {
                        val count = it.read(buffer)
                        if (count < 0) break
                        require(count <= max - out.size())
                        out.write(buffer, 0, count)
                    }
                    out.toByteArray()
                }
            }
            require(bytes.isNotEmpty())
            val type = if (image) "image" else "file"
            val request = JSONObject().put("type", type).put("name", name).put("mimeType", mime).put("sizeBytes", bytes.size)
            val signed = sign(environmentId, threadId, request)
            val id = signed.getString("attachmentId")
            val path = signed.getString("relativeUrl")
            require(id.isNotBlank() && id.length <= 256 && path.length <= 4096)
            val prefix = "/api/attachments/upload/"
            require(path.startsWith(prefix))
            val token = path.removePrefix(prefix)
            require(token.isNotEmpty() && token != "." && token != ".." && token.all { it in 'a'..'z' || it in 'A'..'Z' || it in '0'..'9' || it == '_' || it == '-' || it == '.' })
            val response = upload(environmentId, path, mime, bytes)
            require(response.status == 200)
            val result = JSONObject(response.body)
            require(result.getString("id") == id && result.getString("type") == type && result.getString("name") == name && result.getString("mimeType") == mime && result.getLong("sizeBytes") == bytes.size.toLong())
            val blob = result.getJSONObject("blob")
            require(blob.getString("path").isNotBlank() && blob.getLong("sizeBytes") == bytes.size.toLong())
            return result
        } catch (e: CancellationException) {
            throw e
        } catch (_: Exception) {
            throw IllegalStateException("Attachment upload failed.")
        }
    }
}
