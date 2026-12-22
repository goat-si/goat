package si.goat.mobile.features.devtools.files

import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.features.richcontent.markdown.parseMarkdownFileLink
import si.goat.mobile.features.richcontent.markdown.MARKDOWN_TABLE_DIVIDER
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.features.richcontent.ProvideRichContent
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.core.media.HostCallError
import si.goat.mobile.core.media.GoatRichContentHost
import java.net.URLDecoder
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.material.icons.rounded.SaveAlt
import androidx.activity.result.contract.ActivityResultContracts
import androidx.activity.compose.rememberLauncherForActivityResult
import android.net.Uri
import android.content.Context
import android.widget.MediaController
import android.widget.VideoView
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.OpenInNew
import androidx.compose.material.icons.rounded.Share
import androidx.compose.material.icons.rounded.Warning
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject
import si.goat.mobile.core.media.HostMediaPayload
import si.goat.mobile.core.media.LiveGoatRichContentHost
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.richcontent.RichContentSharing
import si.goat.mobile.features.richcontent.markdown.RichMarkdownDocument
import si.goat.mobile.features.richcontent.media.AttachmentDelimitedTableBody
import si.goat.mobile.features.richcontent.media.AttachmentFileViewer
import si.goat.mobile.features.richcontent.media.AttachmentModeSwitch
import si.goat.mobile.features.richcontent.media.AttachmentPreviewKind
import si.goat.mobile.features.richcontent.media.AttachmentPreviewNotice
import si.goat.mobile.features.richcontent.media.AttachmentZoomableImageBody
import si.goat.mobile.features.richcontent.media.AudioFilePreviewBody
import si.goat.mobile.features.richcontent.media.ExternalViewerOpenResult
import si.goat.mobile.features.richcontent.media.LockedDownHtmlView
import si.goat.mobile.features.richcontent.media.LockedDownSvgView
import si.goat.mobile.features.richcontent.media.PdfPagesBody
import si.goat.mobile.features.richcontent.media.VIDEO_CACHE_FOLDER
import si.goat.mobile.features.richcontent.media.attachmentDelimiter
import si.goat.mobile.features.richcontent.media.buildPdfPreviewArgs
import si.goat.mobile.features.richcontent.media.classifyAttachmentPreviewKind
import si.goat.mobile.features.richcontent.media.parseDelimitedPreview
import java.io.File
import java.net.URLEncoder
import java.util.Locale
import java.util.UUID

enum class WorkspaceFileRichKind(val headerLabel: String) {
    IMAGE("IMAGE"),
    SVG("SVG"),
    PDF("PDF"),
    AUDIO("AUDIO"),
    VIDEO("VIDEO"),
    HTML("HTML"),
    MARKDOWN("MARKDOWN"),
    DELIMITED_TABLE("TABLE"),
    SOURCE_CODE("TEXT"),
    EXTERNAL_BINARY("BINARY"),
}

sealed interface WorkspaceRichMediaState {
    data object Idle : WorkspaceRichMediaState
    data object Loading : WorkspaceRichMediaState
    data class Ready(val kind: WorkspaceFileRichKind, val payload: HostMediaPayload) : WorkspaceRichMediaState
    data class Failed(val kind: WorkspaceFileRichKind, val message: String) : WorkspaceRichMediaState
}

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
                mimeType = headerMime.substringBefore(';').trim().ifEmpty { inferMimeType(relativePath) },
                bytes = bytes,
                sourceUrl = requestPath,
            ),
        )
    }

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

@Composable
internal fun WorkspaceRichBinaryPreviewBody(
    kind: WorkspaceFileRichKind,
    payload: HostMediaPayload,
    onRetry: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    var audioRetryKey by remember(payload) { mutableIntStateOf(0) }

    Column(modifier = modifier.fillMaxWidth()) {
        when (kind) {
            WorkspaceFileRichKind.IMAGE -> Box(Modifier.fillMaxWidth().height(360.dp)) {
                AttachmentZoomableImageBody(payload = payload, onRetry = onRetry, modifier = Modifier.fillMaxWidth())
            }
            WorkspaceFileRichKind.SVG -> {
                val svgXml = remember(payload) { payload.bytes.toString(Charsets.UTF_8) }
                Box(Modifier.fillMaxWidth().height(320.dp).background(colors.screen).padding(12.dp)) {
                    LockedDownSvgView(svgXml = svgXml, contentDescriptionText = payload.name, modifier = Modifier.fillMaxWidth())
                }
            }
            WorkspaceFileRichKind.PDF -> {
                val pdfArgs = remember(payload) { buildPdfPreviewArgs(payload) }
                Box(Modifier.fillMaxWidth().height(420.dp)) {
                    PdfPagesBody(
                        bytes = pdfArgs.bytes,
                        loading = false,
                        errorMessage = null,
                        onRetry = onRetry,
                        sourceUri = pdfArgs.sourceUri,
                        initialPage = pdfArgs.initialPage,
                        modifier = Modifier.fillMaxWidth(),
                    )
                }
            }
            WorkspaceFileRichKind.AUDIO -> Box(Modifier.fillMaxWidth().heightIn(min = 160.dp, max = 260.dp)) {
                AudioFilePreviewBody(
                    bytes = payload.bytes,
                    fileName = payload.name,
                    retryKey = audioRetryKey,
                    onRetry = { audioRetryKey++ },
                    modifier = Modifier.fillMaxWidth(),
                )
            }
            WorkspaceFileRichKind.VIDEO -> WorkspaceInlineVideoBody(payload = payload)
            WorkspaceFileRichKind.HTML -> {
                val html = remember(payload) { payload.bytes.toString(Charsets.UTF_8) }
                Box(Modifier.fillMaxWidth().height(380.dp)) {
                    LockedDownHtmlView(html = html, modifier = Modifier.fillMaxWidth())
                }
            }
            WorkspaceFileRichKind.MARKDOWN -> {
                val md = remember(payload) { payload.bytes.toString(Charsets.UTF_8) }
                Box(Modifier.fillMaxWidth().heightIn(min = 180.dp, max = 420.dp).verticalScroll(rememberScrollState()).padding(14.dp)) {
                    WorkspaceMarkdownDocument(markdown = md, path = LocalWorkspacePreview.current?.path)
                }
            }
            WorkspaceFileRichKind.DELIMITED_TABLE -> {
                val text = remember(payload) { payload.bytes.toString(Charsets.UTF_8) }
                val delimiter = attachmentDelimiter(payload.name, payload.mimeType) ?: ','
                val table = remember(text, delimiter) { parseDelimitedPreview(text, delimiter) }
                Box(Modifier.fillMaxWidth().height(340.dp)) {
                    AttachmentDelimitedTableBody(table = table, modifier = Modifier.fillMaxWidth())
                }
            }
            WorkspaceFileRichKind.EXTERNAL_BINARY,
            WorkspaceFileRichKind.SOURCE_CODE,
            -> WorkspaceExternalFileActions(payload = payload)
        }
        if (kind == WorkspaceFileRichKind.IMAGE || kind == WorkspaceFileRichKind.PDF) {
            WorkspaceSaveShareActions(payload)
        }
    }
}

/** Save to a place the person picks, or share with another app. */
@Composable
private fun WorkspaceSaveShareActions(payload: HostMediaPayload) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var busy by remember(payload) { mutableStateOf(false) }
    var problem by remember(payload) { mutableStateOf<String?>(null) }
    fun attempt(failure: String, action: suspend () -> Boolean) {
        busy = true
        problem = null
        scope.launch {
            try {
                if (!action()) problem = failure
            } finally {
                busy = false
            }
        }
    }
    val saver = rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument(payload.mimeType)) { uri ->
        if (uri != null) attempt(SAVE_FAILED) { withContext(Dispatchers.IO) { writeDocument(context, uri, payload.bytes) } }
    }
    Column(Modifier.fillMaxWidth().padding(14.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
        problem?.let { Text(it, style = MaterialTheme.typography.bodySmall, color = GoatTheme.colors.danger) }
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            PreviewActionButton(Icons.Rounded.SaveAlt, "Save", !busy, Modifier.weight(1f)) {
                if (runCatching { saver.launch(RichContentSharing.safeFileName(payload.name)) }.isFailure) problem = SAVE_FAILED
            }
            PreviewActionButton(Icons.Rounded.Share, "Share", !busy, Modifier.weight(1f)) {
                attempt("Could not share this file.") {
                    RichContentSharing.shareBytesInBackground(context, payload.name, payload.mimeType, payload.bytes)
                }
            }
        }
    }
}

private const val SAVE_FAILED = "Could not save this file."

/** Overwrites the picked document; false when it cannot be written in full. */
internal fun writeDocument(context: Context, uri: Uri, bytes: ByteArray): Boolean = runCatching {
    checkNotNull(context.contentResolver.openOutputStream(uri, "wt")).use { it.write(bytes) }
}.isSuccess

@Composable
private fun PreviewActionButton(icon: ImageVector, label: String, enabled: Boolean, modifier: Modifier, onClick: () -> Unit) {
    val colors = GoatTheme.colors
    OutlinedButton(
        onClick = onClick,
        enabled = enabled,
        shape = RoundedCornerShape(12.dp),
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = modifier.heightIn(min = GoatTokens.MinTouchTarget),
    ) {
        Icon(icon, contentDescription = null, modifier = Modifier.size(16.dp))
        Text(label, color = colors.foreground, modifier = Modifier.padding(start = 6.dp))
    }
}

@Composable
private fun WorkspaceInlineVideoBody(payload: HostMediaPayload) {
    val context = LocalContext.current
    var tempVideoFile by remember(payload) { mutableStateOf<File?>(null) }

    LaunchedEffect(payload) {
        val written = withContext(Dispatchers.IO) {
            runCatching {
                val dir = File(context.cacheDir, VIDEO_CACHE_FOLDER).apply { mkdirs() }
                val ext = payload.name.substringAfterLast('.', "mp4").take(8).ifBlank { "mp4" }
                val file = File(dir, "ws-${UUID.randomUUID()}.$ext")
                file.writeBytes(payload.bytes)
                file
            }.getOrNull()
        }
        tempVideoFile = written
    }

    DisposableEffect(tempVideoFile) {
        val file = tempVideoFile
        onDispose { file?.delete() }
    }

    Column(Modifier.fillMaxWidth()) {
        val file = tempVideoFile
        if (file != null && file.isFile) {
            AndroidView(
                factory = { ctx ->
                    VideoView(ctx).apply {
                        val controller = MediaController(ctx)
                        controller.setAnchorView(this)
                        setMediaController(controller)
                        setVideoPath(file.absolutePath)
                        setOnPreparedListener { mp ->
                            mp.isLooping = false
                            seekTo(1)
                        }
                    }
                },
                modifier = Modifier
                    .fillMaxWidth()
                    .height(260.dp),
            )
        }
        WorkspaceExternalFileActions(payload = payload)
    }
}

@Composable
private fun WorkspaceExternalFileActions(payload: HostMediaPayload) {
    val colors = GoatTheme.colors
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var actionFeedback by remember(payload) { mutableStateOf<String?>(null) }
    val canOpenExternally = remember(context, payload.mimeType) {
        AttachmentFileViewer.canOpenInFileViewer(context, payload.mimeType)
    }
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .padding(14.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Text(
            text = "${payload.name} (${formatByteSize(payload.bytes.size.toLong())})",
            style = MaterialTheme.typography.titleMedium,
            color = colors.foreground,
        )
        Text(text = payload.mimeType, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
        actionFeedback?.let { feedback ->
            Text(text = feedback, style = MaterialTheme.typography.bodySmall, color = colors.danger)
        }
        Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            if (canOpenExternally) {
                OutlinedButton(
                    onClick = {
                        scope.launch {
                            val res = withContext(Dispatchers.IO) {
                                AttachmentFileViewer.openBytesInFileViewer(
                                    context = context,
                                    fileName = payload.name,
                                    mimeType = payload.mimeType,
                                    bytes = payload.bytes,
                                )
                            }
                            actionFeedback = when (res) {
                                ExternalViewerOpenResult.Opened -> null
                                is ExternalViewerOpenResult.NoHandler -> res.message
                                is ExternalViewerOpenResult.Failed -> res.message
                            }
                        }
                    },
                    shape = RoundedCornerShape(12.dp),
                    border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                    modifier = Modifier.weight(1f).heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Icon(Icons.AutoMirrored.Rounded.OpenInNew, contentDescription = null, modifier = Modifier.size(16.dp))
                    Text(" Open", color = colors.foreground)
                }
            }
            OutlinedButton(
                onClick = {
                    scope.launch {
                        val ok = withContext(Dispatchers.IO) {
                            RichContentSharing.shareBytes(
                                context = context,
                                fileName = payload.name,
                                mimeType = payload.mimeType,
                                bytes = payload.bytes,
                            )
                        }
                        actionFeedback = if (ok) null else "Could not share this file."
                    }
                },
                shape = RoundedCornerShape(12.dp),
                border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                modifier = Modifier.weight(1f).heightIn(min = GoatTokens.MinTouchTarget),
            ) {
                Icon(Icons.Rounded.Share, contentDescription = null, modifier = Modifier.size(16.dp))
                Text(" Share", color = colors.foreground)
            }
        }
    }
}

@Composable
internal fun WorkspaceRichTextPreviewBody(
    kind: WorkspaceFileRichKind,
    path: String,
    text: String,
    truncatedNotice: String? = null,
    sourceContent: @Composable () -> Unit,
    modifier: Modifier = Modifier,
) {
    var rendered by remember(path, kind) { mutableStateOf(true) }
    val colors = GoatTheme.colors
    Column(modifier = modifier.fillMaxWidth()) {
        AttachmentModeSwitch(rendered = rendered, onChange = { rendered = it })
        if (!rendered) {
            sourceContent()
        } else {
            if (!truncatedNotice.isNullOrBlank()) {
                AttachmentPreviewNotice(message = truncatedNotice)
            }
            when (kind) {
                WorkspaceFileRichKind.HTML -> Box(Modifier.fillMaxWidth().height(380.dp)) {
                    LockedDownHtmlView(html = text, modifier = Modifier.fillMaxWidth())
                }
                WorkspaceFileRichKind.SVG -> Box(Modifier.fillMaxWidth().height(300.dp).background(colors.screen).padding(12.dp)) {
                    LockedDownSvgView(svgXml = text, contentDescriptionText = path.substringAfterLast('/'), modifier = Modifier.fillMaxWidth())
                }
                WorkspaceFileRichKind.MARKDOWN -> Box(Modifier.fillMaxWidth().heightIn(min = 160.dp, max = 420.dp).verticalScroll(rememberScrollState()).padding(14.dp)) {
                    WorkspaceMarkdownDocument(markdown = text, path = path)
                }
                WorkspaceFileRichKind.DELIMITED_TABLE -> {
                    val delimiter = attachmentDelimiter(path) ?: ','
                    val table = remember(text, delimiter) { parseDelimitedPreview(text, delimiter) }
                    Box(Modifier.fillMaxWidth().height(340.dp)) {
                        AttachmentDelimitedTableBody(table = table, modifier = Modifier.fillMaxWidth())
                    }
                }
                else -> sourceContent()
            }
        }
    }
}

@Composable
internal fun WorkspaceRichMediaLoadingNotice() {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier.fillMaxWidth().padding(16.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        CircularProgressIndicator(color = colors.foreground, strokeWidth = 2.dp, modifier = Modifier.size(20.dp))
        Text("Loading rich preview...", style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted)
    }
}

@Composable
internal fun WorkspaceRichMediaErrorNotice(message: String, onRetry: () -> Unit) {
    val colors = GoatTheme.colors
    Column(modifier = Modifier.fillMaxWidth().padding(14.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Icon(Icons.Rounded.Warning, contentDescription = null, tint = colors.warning, modifier = Modifier.size(18.dp))
            Text("Rich preview unavailable", style = MaterialTheme.typography.titleMedium, color = colors.foreground)
        }
        Text(message, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
        OutlinedButton(
            onClick = onRetry,
            shape = RoundedCornerShape(12.dp),
            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
            modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
        ) {
            Text("Retry", color = colors.foreground)
        }
    }
}

/** What a Markdown preview needs from the browser around it to show images and follow links of its own folder. */
@Immutable
internal class WorkspacePreviewContext(
    val host: GoatRichContentHost,
    val environmentId: String,
    val threadId: String?,
    /** The file on screen, relative to the workspace. */
    val path: String?,
    val loadAsset: suspend (path: String) -> CoreValueResult<HostMediaPayload>,
    val onOpenMarkdownFileLink: (path: String, line: Int?) -> Unit,
)

internal val LocalWorkspacePreview = staticCompositionLocalOf<WorkspacePreviewContext?> { null }

/** RN `FileMarkdownPreview`: images and file links resolve against the folder of the file (FileMarkdownPreview.tsx:110, 207). */
@Composable
private fun WorkspaceMarkdownDocument(markdown: String, path: String?) {
    val preview = LocalWorkspacePreview.current
    if (preview == null || path == null) {
        RichMarkdownDocument(markdown = markdown, modifier = Modifier.fillMaxWidth())
        return
    }
    val rebased = remember(markdown, path) { WorkspaceMarkdownPaths.rebase(markdown, path) }
    val scope = remember(preview) {
        RichContentScope(
            host = WorkspaceImageHost(preview),
            environmentId = preview.environmentId,
            // The renderer draws file links only inside a thread; a project's files have none, and both open below.
            threadId = preview.threadId ?: "workspace-files",
            machineLabel = "",
            onGenUiOpenFile = preview.onOpenMarkdownFileLink,
            canOperateHost = preview.threadId != null,
        )
    }
    val navigator = LocalGoatNavigator.current
    val links = remember(navigator, preview) { fileLinkNavigator(navigator, preview.onOpenMarkdownFileLink) }
    CompositionLocalProvider(LocalGoatNavigator provides links) {
        ProvideRichContent(scope) { RichMarkdownDocument(markdown = rebased, modifier = Modifier.fillMaxWidth()) }
    }
}

/** Reads images of the workspace through the browser, which knows its folder and machine even without a thread. */
private class WorkspaceImageHost(private val preview: WorkspacePreviewContext) : GoatRichContentHost by preview.host {
    override suspend fun loadThreadImage(environmentId: String, threadId: String?, source: String): HostCallResult<HostMediaPayload> {
        val path = WorkspaceMarkdownPaths.workspacePath(source)
            ?: return preview.host.loadThreadImage(environmentId, preview.threadId, source)
        return when (val loaded = preview.loadAsset(path)) {
            is CoreValueResult.Success -> HostCallResult.Success(loaded.value)
            is CoreValueResult.Failure -> HostCallResult.Failure(HostCallError(loaded.errorCode, loaded.message))
        }
    }
}

/** [navigator] with the same stack, except that workspace files go to [openFile]. */
private fun fileLinkNavigator(navigator: GoatNavigator, openFile: (String, Int?) -> Unit): GoatNavigator {
    val registry = GoatDestinationRegistry()
    (navigator.registry.registeredNames + GoatRouteName.ThreadFile).forEach { name ->
        registry.registerPartial(name, { name != GoatRouteName.ThreadFile && navigator.canDraw(it) }) {}
    }
    return GoatNavigator(navigator.state, registry, navigator.effects) { route ->
        if (route is GoatRoute.ThreadFile) openFile(route.path.joinToString("/"), route.line) else navigator.onUnregisteredRoute(route)
    }
}

/** Rewrites the relative paths a Markdown file names so that they start at the workspace folder. */
internal object WorkspaceMarkdownPaths {
    private val FENCE = Regex("""^\s{0,3}(`{3,}|~{3,})(.*)$""")
    private val QUOTE = Regex("""^\s{0,3}>""")
    private val HEADING = Regex("""^\s{0,3}#{1,6}(\s|$)""")
    private val BLOCK_START = Regex("""^\s{0,3}#{1,6}(\s|$)|^\s*([-*+]|\d{1,9}[.)])\s""")
    // A scheme such as "https:", but not a file position such as "App.kt:12".
    private val SCHEME = Regex("""^[A-Za-z][A-Za-z0-9+.-]*:(?!\d)""")

    /** Reads whole blocks, as the renderer does: a link's label may wrap, but a stray bracket stays within its block. */
    fun rebase(markdown: String, documentPath: String): String {
        val folder = documentPath.trim('/').split('/').dropLast(1).filter { it.isNotEmpty() }
        val out = mutableListOf<String>()
        val block = mutableListOf<String>()
        fun endBlock() {
            if (block.isNotEmpty()) out += rebaseBlock(block.joinToString("\n"), folder)
            block.clear()
        }
        var fence: String? = null
        var inTable = false
        val lines = markdown.split("\n")
        lines.forEachIndexed { index, line ->
            val marker = FENCE.matchEntire(line.removeSuffix("\r"))
            val open = fence
            if (open != null) {
                if (marker != null && marker.groupValues[1].startsWith(open) && marker.groupValues[2].isBlank()) fence = null
                out += line
            } else if (marker != null && !(marker.groupValues[1][0] == '`' && '`' in marker.groupValues[2])) {
                endBlock()
                fence = marker.groupValues[1]
                out += line
            } else {
                val next = lines.getOrNull(index + 1)?.removeSuffix("\r")
                inTable = '|' in line && (inTable || (next != null && MARKDOWN_TABLE_DIVIDER.matches(next)))
                val startsQuote = QUOTE.containsMatchIn(line) && block.lastOrNull()?.let(QUOTE::containsMatchIn) != true
                if (inTable || startsQuote || line.isBlank() || BLOCK_START.containsMatchIn(line)) endBlock()
                block += line
                if (inTable || HEADING.containsMatchIn(line)) endBlock()
            }
        }
        endBlock()
        return out.joinToString("\n")
    }

    /** The workspace path an image source names, or null for a web, data, home or absolute source. */
    fun workspacePath(source: String): String? {
        if (!isRelative(source)) return null
        val path = source.substringBefore('?').substringBefore('#').removePrefix("./")
        return runCatching { URLDecoder.decode(path.replace("+", "%2B"), "UTF-8") }.getOrDefault(path)
    }

    private fun isRelative(target: String): Boolean =
        target.isNotBlank() && target[0] !in "#/~\\?" && !SCHEME.containsMatchIn(target)

    private fun rebaseBlock(line: String, folder: List<String>): String {
        if ("](" !in line) return line
        val out = StringBuilder(line.length + 32)
        val openBrackets = ArrayDeque<Boolean>()
        var i = 0
        while (i < line.length) {
            val c = line[i]
            when {
                c == '\\' && i + 1 < line.length -> {
                    out.append(line, i, i + 2)
                    i += 2
                }
                c == '`' -> {
                    val end = codeSpanEnd(line, i)
                    out.append(line, i, end)
                    i = end
                }
                c == ']' && line.getOrNull(i + 1) == '(' && openBrackets.isNotEmpty() -> {
                    val isImage = openBrackets.removeLast()
                    val target = targetRange(line, i + 2)
                    out.append(line, i, target.first).append(rebaseTarget(line.substring(target), isImage, folder))
                    i = target.last + 1
                }
                else -> {
                    if (c == '[') openBrackets.addLast(i > 0 && line[i - 1] == '!') else if (c == ']') openBrackets.removeLastOrNull()
                    out.append(c)
                    i++
                }
            }
        }
        return out.toString()
    }

    /** Past the code span that starts at [start], or past its backticks when it never closes. */
    private fun codeSpanEnd(line: String, start: Int): Int {
        var open = start
        while (open < line.length && line[open] == '`') open++
        val ticks = line.substring(start, open)
        var at = line.indexOf(ticks, open)
        while (at >= 0) {
            var end = at
            while (end < line.length && line[end] == '`') end++
            if (end - at == ticks.length) return end
            at = line.indexOf(ticks, end)
        }
        return open
    }

    private fun targetRange(line: String, from: Int): IntRange {
        var start = from
        while (start < line.length && line[start].isWhitespace()) start++
        if (line.getOrNull(start) == '<') {
            val close = line.indexOf('>', start)
            if (close > 0) return start + 1 until close
        }
        var depth = 0
        var end = start
        while (end < line.length && !line[end].isWhitespace()) {
            if (line[end] == '(') depth++
            if (line[end] == ')' && depth-- == 0) break
            end += if (line[end] == '\\') 2 else 1
        }
        return start until minOf(end, line.length)
    }

    private fun rebaseTarget(target: String, isImage: Boolean, folder: List<String>): String {
        if (!isRelative(target) || (!isImage && parseMarkdownFileLink(target) == null)) return target
        val pathEnd = target.indexOfFirst { it == '?' || it == '#' }.let { if (it < 0) target.length else it }
        val segments = folder.toMutableList()
        for (segment in target.substring(0, pathEnd).replace('\\', '/').split('/')) {
            when (segment) {
                "", "." -> Unit
                // A path that leaves the workspace stays as written; the browser cannot open it.
                ".." -> if (segments.removeLastOrNull() == null) return target
                else -> segments += segment
            }
        }
        if (segments.isEmpty()) return target
        // "./" keeps a bare folder or file name recognizable as a file link.
        return (if (isImage) "" else "./") + segments.joinToString("/") + target.substring(pathEnd)
    }
}
