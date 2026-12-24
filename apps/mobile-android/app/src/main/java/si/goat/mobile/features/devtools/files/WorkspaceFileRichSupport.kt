package si.goat.mobile.features.devtools.files

import java.net.URLEncoder
import java.util.Locale
import org.json.JSONObject
import si.goat.mobile.core.media.HostMediaPayload
import si.goat.mobile.core.media.LiveGoatRichContentHost
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.richcontent.media.AttachmentPreviewKind
import si.goat.mobile.features.richcontent.media.attachmentDelimiter
import si.goat.mobile.features.richcontent.media.classifyAttachmentPreviewKind

/**
 * Classifies workspace files for rich/binary viewing (`S4-01`) and extracts canonical
 * `workspace_asset_url` download paths with strict [LiveGoatRichContentHost.isAllowedRichAssetPath] validation.
 */
object WorkspaceFileRichSupport {
    const val METHOD_WORKSPACE_ASSET_URL = "workspace_asset_url"
    const val MAX_INLINE_BINARY_BYTES: Long = 16L * 1024L * 1024L
    const val MAX_FULL_RICH_TEXT_BYTES: Long = 512L * 1024L

    /**
     * Maps known binary/rich extensions to rich viewers while keeping unrecognized source extensions
     * (`.proto`, `.tf`, `.hcl`, `.nix`, `.zig`, `BUILD`, `CODEOWNERS`) on `SOURCE_CODE` (`workspace_read_file`).
     */
    fun classify(path: String, mimeType: String? = null): WorkspaceFileRichKind {
        val ext = path.substringBefore('?').substringAfterLast('.', "").lowercase(Locale.US)
        if (ext == "svg" || mimeType?.lowercase(Locale.US)?.startsWith("image/svg+xml") == true) {
            return WorkspaceFileRichKind.SVG
        }
        if (attachmentDelimiter(path, mimeType) != null) {
            return WorkspaceFileRichKind.DELIMITED_TABLE
        }
        return when (classifyAttachmentPreviewKind(path, mimeType)) {
            AttachmentPreviewKind.IMAGE -> WorkspaceFileRichKind.IMAGE
            AttachmentPreviewKind.PDF -> WorkspaceFileRichKind.PDF
            AttachmentPreviewKind.AUDIO -> WorkspaceFileRichKind.AUDIO
            AttachmentPreviewKind.VIDEO -> WorkspaceFileRichKind.VIDEO
            AttachmentPreviewKind.HTML -> WorkspaceFileRichKind.HTML
            AttachmentPreviewKind.MARKDOWN -> WorkspaceFileRichKind.MARKDOWN
            AttachmentPreviewKind.ARCHIVE,
            AttachmentPreviewKind.SQLITE,
            -> WorkspaceFileRichKind.EXTERNAL_BINARY
            AttachmentPreviewKind.TEXT,
            AttachmentPreviewKind.UNSUPPORTED,
            -> WorkspaceFileRichKind.SOURCE_CODE
        }
    }

    fun requiresBinaryAssetFetch(kind: WorkspaceFileRichKind): Boolean = kind in setOf(
        WorkspaceFileRichKind.IMAGE,
        WorkspaceFileRichKind.PDF,
        WorkspaceFileRichKind.AUDIO,
        WorkspaceFileRichKind.VIDEO,
        WorkspaceFileRichKind.EXTERNAL_BINARY,
    )

    fun supportsRichTextRender(kind: WorkspaceFileRichKind): Boolean = kind in setOf(
        WorkspaceFileRichKind.HTML,
        WorkspaceFileRichKind.SVG,
        WorkspaceFileRichKind.MARKDOWN,
        WorkspaceFileRichKind.DELIMITED_TABLE,
    )

    fun inferMimeType(path: String): String =
        when (path.substringBefore('?').substringAfterLast('.', "").lowercase(Locale.US)) {
            "png" -> "image/png"
            "jpg", "jpeg" -> "image/jpeg"
            "gif" -> "image/gif"
            "webp" -> "image/webp"
            "heic" -> "image/heic"
            "heif" -> "image/heif"
            "bmp" -> "image/bmp"
            "ico" -> "image/x-icon"
            "svg" -> "image/svg+xml"
            "pdf" -> "application/pdf"
            "mp4", "m4v" -> "video/mp4"
            "mov" -> "video/quicktime"
            "webm" -> "video/webm"
            "mkv" -> "video/x-matroska"
            "mp3" -> "audio/mpeg"
            "wav" -> "audio/wav"
            "m4a" -> "audio/mp4"
            "ogg", "oga" -> "audio/ogg"
            "flac" -> "audio/flac"
            "aac" -> "audio/aac"
            "opus" -> "audio/opus"
            "html", "htm" -> "text/html"
            "md", "mdx", "markdown" -> "text/markdown"
            "csv" -> "text/csv"
            "tsv" -> "text/tab-separated-values"
            "zip" -> "application/zip"
            "doc" -> "application/msword"
            "docx" -> "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
            "xls" -> "application/vnd.ms-excel"
            "xlsx" -> "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
            "ppt" -> "application/vnd.ms-powerpoint"
            "pptx" -> "application/vnd.openxmlformats-officedocument.presentationml.presentation"
            else -> "application/octet-stream"
        }

    /**
     * Validates `workspace_asset_url` strictly via [LiveGoatRichContentHost.isAllowedRichAssetPath]
     * (`/api/assets/<token>/<name>` only; rejects `/api/account/status`, whitespace, control chars,
     * while allowing valid filenames like `report..v2.png`).
     */
    fun extractRelativeAssetUrl(rawJson: String): String? {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: return null
        val asset = root.optJSONObject("assetUrl")
            ?: root.optJSONObject("value")?.optJSONObject("assetUrl")
            ?: root
        val raw = asset.optString("relativeUrl", "").trim()
            .ifEmpty { asset.optString("url", "").trim() }
        if (raw.isEmpty() || !LiveGoatRichContentHost.isAllowedRichAssetPath(raw)) {
            return null
        }
        return raw
    }

    /** Mints and downloads one workspace file as bytes. */
    internal suspend fun fetchAsset(
        rpc: LiveViewHostRpc,
        target: LiveFilesTarget,
        relativePath: String,
        clientRequestId: String,
    ): CoreValueResult<HostMediaPayload> {
        val params = JSONObject().put("cwd", target.cwd).put("relativePath", relativePath)
        target.rawThreadId?.let { params.put("threadId", it) }
        target.machineRef?.let { params.put("machine", it) }
        val minted = rpc.performLiveViewRpc(target.transportEnvId, METHOD_WORKSPACE_ASSET_URL, params, clientRequestId)
        if (minted is CoreValueResult.Failure) return minted
        val relativeUrl = extractRelativeAssetUrl((minted as CoreValueResult.Success).value)
            ?: return CoreValueResult.Failure("Host returned an invalid workspace asset URL.")
        val requestPath = appendMachineQuery(relativeUrl, target.machineRef?.optString("nodeId")?.takeIf { it.isNotBlank() })
        val fetched = rpc.fetchDeviceHttpBytes(target.transportEnvId, requestPath)
        if (fetched is CoreValueResult.Failure) return fetched
        val (bytes, headerMime) = (fetched as CoreValueResult.Success).value
        return CoreValueResult.Success(
            HostMediaPayload(
                name = relativePath.substringAfterLast('/').ifBlank { "file" },
                // No app opens a bare "bytes" type, so the name decides then.
                mimeType = headerMime.substringBefore(';').trim()
                    .takeUnless { it.isEmpty() || it == "application/octet-stream" } ?: inferMimeType(relativePath),
                bytes = bytes,
                sourceUrl = requestPath,
            ),
        )
    }

    /**
     * Whether the computer refused to read a file as text because it is not text. That refusal shares the code
     * failed_precondition with others, so the message decides, as in [mayBeFolder].
     */
    internal fun isBinaryRefusal(failure: CoreValueResult.Failure): Boolean =
        failure.errorCode == "binary_file" || BINARY_FILE.containsMatchIn(failure.message)

    private val BINARY_FILE = Regex("binary_file|file is binary", RegexOption.IGNORE_CASE)

    /**
     * Whether a failed read may mean the path is a folder. The host answers `failed_precondition` with the reason
     * `path_not_file`, but the shared client passes on only the code and the message, and other refusals share the code.
     */
    internal fun mayBeFolder(failure: CoreValueResult.Failure): Boolean =
        failure.errorCode in setOf("failed_precondition", "path_not_file") || PATH_NOT_FILE.containsMatchIn(failure.message)

    private val PATH_NOT_FILE = Regex("path_not_file|not a file|is a directory", RegexOption.IGNORE_CASE)

    fun appendMachineQuery(path: String, machineNodeId: String?): String {
        val node = machineNodeId?.trim().orEmpty()
        if (node.isEmpty() || path.contains("?machine=") || path.contains("&machine=")) return path
        val sep = if ('?' in path) '&' else '?'
        return "$path${sep}machine=${URLEncoder.encode(node, "UTF-8")}"
    }
}
