package si.goat.mobile.features.devtools.files

import androidx.compose.ui.res.stringResource
import si.goat.mobile.R
import si.goat.mobile.designsystem.l10n.filesCopy
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.features.richcontent.ProvideRichContent
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.core.media.HostCallError
import si.goat.mobile.core.media.GoatRichContentHost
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
import si.goat.mobile.core.media.HostMediaPayload
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.richcontent.RichContentSharing
import si.goat.mobile.features.richcontent.markdown.RichMarkdownDocument
import si.goat.mobile.features.richcontent.media.AttachmentDelimitedTableBody
import si.goat.mobile.features.richcontent.media.AttachmentFileViewer
import si.goat.mobile.features.richcontent.media.AttachmentModeSwitch
import si.goat.mobile.features.richcontent.media.AttachmentPreviewNotice
import si.goat.mobile.features.richcontent.media.AttachmentZoomableImageBody
import si.goat.mobile.features.richcontent.media.AudioFilePreviewBody
import si.goat.mobile.features.richcontent.media.ExternalViewerOpenResult
import si.goat.mobile.features.richcontent.media.LockedDownSvgView
import si.goat.mobile.features.richcontent.media.PdfPagesBody
import si.goat.mobile.features.richcontent.media.VIDEO_CACHE_FOLDER
import si.goat.mobile.features.richcontent.media.attachmentDelimiter
import si.goat.mobile.features.richcontent.media.buildPdfPreviewArgs
import si.goat.mobile.features.richcontent.media.parseDelimitedPreview
import java.io.File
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
                    WorkspaceHtmlDocument(html, LocalWorkspacePreview.current?.path, modifier = Modifier.fillMaxWidth())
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
        problem?.let { Text(filesCopy().message(it), style = MaterialTheme.typography.bodySmall, color = GoatTheme.colors.danger) }
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            PreviewActionButton(Icons.Rounded.SaveAlt, filesCopy()("Save"), !busy, Modifier.weight(1f)) {
                if (runCatching { saver.launch(RichContentSharing.safeFileName(payload.name)) }.isFailure) problem = SAVE_FAILED
            }
            PreviewActionButton(Icons.Rounded.Share, filesCopy()("Share"), !busy, Modifier.weight(1f)) {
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
            Text(text = filesCopy().message(feedback), style = MaterialTheme.typography.bodySmall, color = colors.danger)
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
                    Text(" " + stringResource(R.string.action_open), color = colors.foreground)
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
                Text(" " + stringResource(R.string.action_share), color = colors.foreground)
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
                    WorkspaceHtmlDocument(text, path, modifier = Modifier.fillMaxWidth())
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
        Text(filesCopy()("Loading rich preview..."), style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted)
    }
}

@Composable
internal fun WorkspaceRichMediaErrorNotice(message: String, onRetry: () -> Unit) {
    val colors = GoatTheme.colors
    Column(modifier = Modifier.fillMaxWidth().padding(14.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Icon(Icons.Rounded.Warning, contentDescription = null, tint = colors.warning, modifier = Modifier.size(18.dp))
            Text(filesCopy()("Rich preview unavailable"), style = MaterialTheme.typography.titleMedium, color = colors.foreground)
        }
        Text(filesCopy().message(message), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
        OutlinedButton(
            onClick = onRetry,
            shape = RoundedCornerShape(12.dp),
            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
            modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
        ) {
            Text(filesCopy()("Retry"), color = colors.foreground)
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
    // The links of a file outside the workspace do not start at the workspace.
    if (preview == null || path == null || WorkspaceFilePaths.isAbsolute(path)) {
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
