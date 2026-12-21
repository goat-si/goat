package si.goat.mobile.features.devtools.files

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
import androidx.compose.material.icons.rounded.Videocam
import androidx.compose.material.icons.rounded.Warning
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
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
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject
import si.goat.mobile.core.media.HostMediaPayload
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.richcontent.RichContentSharing
import si.goat.mobile.features.richcontent.markdown.RichMarkdownDocument
import si.goat.mobile.features.richcontent.media.AttachmentDelimitedTableBody
import si.goat.mobile.features.richcontent.media.AttachmentFileViewer
import si.goat.mobile.features.richcontent.media.AttachmentModeSwitch
import si.goat.mobile.features.richcontent.media.AttachmentPreviewKind
import si.goat.mobile.features.richcontent.media.AttachmentZoomableImageBody
import si.goat.mobile.features.richcontent.media.AudioFilePreviewBody
import si.goat.mobile.features.richcontent.media.ExternalViewerOpenResult
import si.goat.mobile.features.richcontent.media.LockedDownHtmlView
import si.goat.mobile.features.richcontent.media.LockedDownSvgView
import si.goat.mobile.features.richcontent.media.PdfPagesBody
import si.goat.mobile.features.richcontent.media.attachmentDelimiter
import si.goat.mobile.features.richcontent.media.buildPdfPreviewArgs
import si.goat.mobile.features.richcontent.media.classifyAttachmentPreviewKind
import si.goat.mobile.features.richcontent.media.parseDelimitedPreview
import java.net.URLEncoder
import java.util.Locale

enum class WorkspaceFileRichKind {
    IMAGE,
    SVG,
    PDF,
    AUDIO,
    VIDEO,
    HTML,
    MARKDOWN,
    DELIMITED_TABLE,
    SOURCE_CODE,
    EXTERNAL_BINARY,
}

sealed interface WorkspaceRichMediaState {
    data object Idle : WorkspaceRichMediaState
    data object Loading : WorkspaceRichMediaState
    data class Ready(val kind: WorkspaceFileRichKind, val payload: HostMediaPayload) : WorkspaceRichMediaState
    data class Failed(val kind: WorkspaceFileRichKind, val message: String) : WorkspaceRichMediaState
}

/**
 * Classifies workspace files for rich/binary viewing (`S4-01`) and extracts canonical
 * `workspace_asset_url` download paths without reflection.
 */
object WorkspaceFileRichSupport {
    const val METHOD_WORKSPACE_ASSET_URL = "workspace_asset_url"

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
            AttachmentPreviewKind.UNSUPPORTED,
            -> WorkspaceFileRichKind.EXTERNAL_BINARY
            AttachmentPreviewKind.TEXT -> WorkspaceFileRichKind.SOURCE_CODE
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

    fun extractRelativeAssetUrl(rawJson: String): String? {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: return null
        val asset = root.optJSONObject("assetUrl")
            ?: root.optJSONObject("value")?.optJSONObject("assetUrl")
            ?: root
        val raw = asset.optString("relativeUrl", "").trim()
            .ifEmpty { asset.optString("url", "").trim() }
        if (raw.isEmpty() || !raw.startsWith("/api/") || raw.contains("..") || raw.contains('\\') || raw.contains('#')) {
            return null
        }
        return raw
    }

    fun appendMachineQuery(path: String, machineNodeId: String?): String {
        val node = machineNodeId?.trim().orEmpty()
        if (node.isEmpty() || path.contains("?machine=") || path.contains("&machine=")) return path
        val sep = if ('?' in path) '&' else '?'
        return "$path${sep}machine=${URLEncoder.encode(node, "UTF-8")}"
    }
}

/**
 * Delegates binary/rich workspace files (`IMAGE`, `SVG`, `PDF`, `AUDIO`, `VIDEO`, `HTML`,
 * `MARKDOWN`, `DELIMITED_TABLE`, `EXTERNAL_BINARY`) to GOAT's native rich viewers instead of
 * failing closed on monochrome plain text (`S4-01`).
 */
@Composable
internal fun WorkspaceRichBinaryPreviewBody(
    kind: WorkspaceFileRichKind,
    payload: HostMediaPayload,
    onRetry: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var audioRetryKey by remember(payload) { mutableIntStateOf(0) }
    var actionFeedback by remember(payload) { mutableStateOf<String?>(null) }

    Column(modifier = modifier.fillMaxWidth()) {
        when (kind) {
            WorkspaceFileRichKind.IMAGE -> Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .height(360.dp),
            ) {
                AttachmentZoomableImageBody(
                    payload = payload,
                    onRetry = onRetry,
                    modifier = Modifier.fillMaxWidth(),
                )
            }
            WorkspaceFileRichKind.SVG -> {
                val svgXml = remember(payload) { payload.bytes.toString(Charsets.UTF_8) }
                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .height(320.dp)
                        .background(colors.screen)
                        .padding(12.dp),
                ) {
                    LockedDownSvgView(
                        svgXml = svgXml,
                        contentDescriptionText = payload.name,
                        modifier = Modifier.fillMaxWidth(),
                    )
                }
            }
            WorkspaceFileRichKind.PDF -> {
                val pdfArgs = remember(payload) { buildPdfPreviewArgs(payload) }
                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .height(420.dp),
                ) {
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
            WorkspaceFileRichKind.AUDIO -> Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = 160.dp, max = 260.dp),
            ) {
                AudioFilePreviewBody(
                    bytes = payload.bytes,
                    fileName = payload.name,
                    retryKey = audioRetryKey,
                    onRetry = { audioRetryKey++ },
                    modifier = Modifier.fillMaxWidth(),
                )
            }
            WorkspaceFileRichKind.HTML -> {
                val html = remember(payload) { payload.bytes.toString(Charsets.UTF_8) }
                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .height(380.dp),
                ) {
                    LockedDownHtmlView(html = html, modifier = Modifier.fillMaxWidth())
                }
            }
            WorkspaceFileRichKind.MARKDOWN -> {
                val md = remember(payload) { payload.bytes.toString(Charsets.UTF_8) }
                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = 180.dp, max = 420.dp)
                        .verticalScroll(rememberScrollState())
                        .padding(14.dp),
                ) {
                    RichMarkdownDocument(markdown = md, modifier = Modifier.fillMaxWidth())
                }
            }
            WorkspaceFileRichKind.VIDEO,
            WorkspaceFileRichKind.EXTERNAL_BINARY,
            WorkspaceFileRichKind.DELIMITED_TABLE,
            WorkspaceFileRichKind.SOURCE_CODE,
            -> {
                val canOpenExternally = remember(context, payload.mimeType) {
                    AttachmentFileViewer.canOpenInFileViewer(context, payload.mimeType)
                }
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(14.dp),
                    verticalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        if (kind == WorkspaceFileRichKind.VIDEO) {
                            Icon(Icons.Rounded.Videocam, contentDescription = null, tint = colors.foregroundMuted, modifier = Modifier.size(20.dp))
                        }
                        Text(
                            text = if (kind == WorkspaceFileRichKind.VIDEO) {
                                "Video ready (${formatByteSize(payload.bytes.size.toLong())})"
                            } else {
                                "File ready (${formatByteSize(payload.bytes.size.toLong())})"
                            },
                            style = MaterialTheme.typography.titleMedium,
                            color = colors.foreground,
                        )
                    }
                    Text(
                        text = payload.mimeType,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                    )
                    actionFeedback?.let { feedback ->
                        Text(text = feedback, style = MaterialTheme.typography.bodySmall, color = colors.danger)
                    }
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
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
                                modifier = Modifier
                                    .weight(1f)
                                    .heightIn(min = GoatTokens.MinTouchTarget),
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
                            modifier = Modifier
                                .weight(1f)
                                .heightIn(min = GoatTokens.MinTouchTarget),
                        ) {
                            Icon(Icons.Rounded.Share, contentDescription = null, modifier = Modifier.size(16.dp))
                            Text(" Share", color = colors.foreground)
                        }
                    }
                }
            }
        }
    }
}

@Composable
internal fun WorkspaceRichTextPreviewBody(
    kind: WorkspaceFileRichKind,
    path: String,
    text: String,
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
            when (kind) {
                WorkspaceFileRichKind.HTML -> Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .height(380.dp),
                ) {
                    LockedDownHtmlView(html = text, modifier = Modifier.fillMaxWidth())
                }
                WorkspaceFileRichKind.SVG -> Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .height(300.dp)
                        .background(colors.screen)
                        .padding(12.dp),
                ) {
                    LockedDownSvgView(
                        svgXml = text,
                        contentDescriptionText = path.substringAfterLast('/'),
                        modifier = Modifier.fillMaxWidth(),
                    )
                }
                WorkspaceFileRichKind.MARKDOWN -> Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = 160.dp, max = 420.dp)
                        .verticalScroll(rememberScrollState())
                        .padding(14.dp),
                ) {
                    RichMarkdownDocument(markdown = text, modifier = Modifier.fillMaxWidth())
                }
                WorkspaceFileRichKind.DELIMITED_TABLE -> {
                    val delimiter = attachmentDelimiter(path) ?: ','
                    val table = remember(text, delimiter) { parseDelimitedPreview(text, delimiter) }
                    Box(
                        modifier = Modifier
                            .fillMaxWidth()
                            .height(340.dp),
                    ) {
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
        modifier = Modifier
            .fillMaxWidth()
            .padding(16.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        CircularProgressIndicator(
            color = colors.foreground,
            strokeWidth = 2.dp,
            modifier = Modifier.size(20.dp),
        )
        Text(
            text = "Loading rich preview...",
            style = MaterialTheme.typography.bodyMedium,
            color = colors.foregroundMuted,
        )
    }
}

@Composable
internal fun WorkspaceRichMediaErrorNotice(message: String, onRetry: () -> Unit) {
    val colors = GoatTheme.colors
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .padding(14.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Icon(Icons.Rounded.Warning, contentDescription = null, tint = colors.warning, modifier = Modifier.size(18.dp))
            Text(text = "Rich preview unavailable", style = MaterialTheme.typography.titleMedium, color = colors.foreground)
        }
        Text(text = message, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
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
