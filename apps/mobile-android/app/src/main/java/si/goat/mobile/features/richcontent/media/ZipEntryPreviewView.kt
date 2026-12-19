package si.goat.mobile.features.richcontent.media

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.AddComment
import androidx.compose.material.icons.outlined.Description
import androidx.compose.material.icons.outlined.Share
import androidx.compose.material.icons.outlined.Visibility
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import si.goat.mobile.R
import si.goat.mobile.core.HostMediaPayload
import si.goat.mobile.features.richcontent.ProvideRichContent
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.features.richcontent.RichContentSharing
import si.goat.mobile.features.richcontent.markdown.RichMarkdownDocument
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

/** In-place preview of a single file selected inside [ZipArchiveScreenBody] (`ZipArchiveView.tsx:661-900`). */
@Composable
internal fun ZipEntryPreviewScreen(
    archiveName: String,
    entry: ZipEntryData,
    markdownScope: RichContentScope?,
    draftTarget: AttachmentDraftTarget?,
    onBack: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val context = LocalContext.current
    val coroutineScope = rememberCoroutineScope()
    val dispatchers = LocalAttachmentDispatchers.current
    val kind = remember(entry) { classifyAttachmentPreviewKind(entry.name, entry.mimeType) }
    val isText = kind == AttachmentPreviewKind.TEXT ||
        kind == AttachmentPreviewKind.MARKDOWN ||
        kind == AttachmentPreviewKind.HTML
    val textPreview = remember(entry, isText) {
        if (isText) decodeTextPreview(entry.bytes) else null
    }
    val table = remember(entry, textPreview) {
        val delimiter = attachmentDelimiter(entry.name, entry.mimeType)
        if (textPreview != null && delimiter != null) parseDelimitedPreview(textPreview.text, delimiter) else null
    }
    var rendered by remember(entry) { mutableStateOf(true) }
    var audioRetryKey by remember(entry) { mutableIntStateOf(0) }
    var busy by remember { mutableStateOf(false) }
    var alertDialog by remember { mutableStateOf<Pair<String, String>?>(null) }

    val (renderedMode, activeMode) = resolveAttachmentPresentation(kind, table != null, rendered)
    val showSwitch = renderedMode == AttachmentRenderedMode.MARKDOWN ||
        renderedMode == AttachmentRenderedMode.HTML
    val canOpenExternal = remember(context, entry.mimeType) {
        AttachmentFileViewer.canOpenInFileViewer(context, entry.mimeType)
    }

    val folders = entry.path.split('/').dropLast(1)
    val subtitle = stringResource(
        R.string.files_subtitle_with_size,
        (listOf(archiveName) + folders).joinToString(" / "),
        formatAttachmentSize(entry.sizeBytes),
    )

    val saveEntry: () -> Unit = {
        if (!busy) {
            busy = true
            coroutineScope.launch {
                val ok = withContext(Dispatchers.IO) {
                    RichContentSharing.shareBytes(
                        context = context,
                        fileName = entry.name,
                        mimeType = entry.mimeType,
                        bytes = entry.bytes,
                    )
                }
                busy = false
                if (!ok) {
                    alertDialog = context.getString(R.string.files_save_failed_title) to
                        context.getString(R.string.common_please_try_again)
                }
            }
        }
    }

    // RN addToChat (ZipArchiveView.tsx:762-768): the entry joins the draft; a refusal or failure shows its message.
    val addToChat: () -> Unit = {
        val target = draftTarget
        if (!busy && target != null) {
            busy = true
            coroutineScope.launch {
                val failure = try {
                    withContext(dispatchers.io) { target.addFile(entry.name, entry.mimeType, entry.bytes) }
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (error: Exception) {
                    error.message?.takeIf { it.isNotBlank() } ?: context.getString(R.string.common_please_try_again)
                } finally {
                    busy = false
                }
                if (failure != null) {
                    alertDialog = context.getString(R.string.files_add_to_chat_failed_title) to failure
                }
            }
        }
    }

    val openInViewer: () -> Unit = {
        if (!busy && canOpenExternal) {
            busy = true
            coroutineScope.launch {
                val uriResult = withContext(Dispatchers.IO) {
                    runCatching { AttachmentFileViewer.prepareContentUri(context, entry.name, entry.bytes) }
                }
                val result = uriResult.fold(
                    onSuccess = { uri -> AttachmentFileViewer.launchContentUri(context, uri, entry.mimeType) },
                    onFailure = { error ->
                        ExternalViewerOpenResult.Failed(
                            AttachmentFileViewer.nativeViewerErrorMessage(error, context.resources),
                        )
                    },
                )
                busy = false
                val openFailedTitle = context.getString(R.string.files_open_document_failed_title)
                when (result) {
                    ExternalViewerOpenResult.Opened -> Unit
                    is ExternalViewerOpenResult.NoHandler -> alertDialog = openFailedTitle to result.message
                    is ExternalViewerOpenResult.Failed -> alertDialog = openFailedTitle to result.message
                }
            }
        }
    }

    Column(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen)
            .windowInsetsPadding(WindowInsets.navigationBars),
    ) {
        AttachmentScreenTopBar(
            title = entry.name,
            subtitle = subtitle,
            onBack = onBack,
            trailing = {
                if (renderedMode != null) {
                    IconButton(
                        onClick = { rendered = !rendered },
                        modifier = Modifier.size(GoatTokens.MinTouchTarget),
                    ) {
                        Icon(
                            imageVector = if (rendered) Icons.Outlined.Description else Icons.Outlined.Visibility,
                            contentDescription = stringResource(
                                if (rendered) R.string.files_show_source else R.string.files_show_preview,
                            ),
                            tint = colors.foreground,
                            modifier = Modifier.size(20.dp),
                        )
                    }
                }
                if (draftTarget != null) {
                    IconButton(
                        onClick = addToChat,
                        enabled = !busy,
                        modifier = Modifier.size(GoatTokens.MinTouchTarget),
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.AddComment,
                            contentDescription = stringResource(R.string.files_add_to_chat),
                            tint = colors.foreground,
                            modifier = Modifier.size(20.dp),
                        )
                    }
                }
                IconButton(
                    onClick = saveEntry,
                    enabled = !busy,
                    modifier = Modifier.size(GoatTokens.MinTouchTarget),
                ) {
                    Icon(
                        imageVector = Icons.Outlined.Share,
                        contentDescription = stringResource(R.string.files_save_file),
                        tint = colors.foreground,
                        modifier = Modifier.size(20.dp),
                    )
                }
            },
        )

        HorizontalDivider(color = colors.border, thickness = GoatTokens.BorderWidth)

        if (showSwitch && textPreview != null) {
            AttachmentModeSwitch(rendered = rendered, onChange = { rendered = it })
        }

        val entryPayload = remember(entry) {
            HostMediaPayload(name = entry.name, mimeType = entry.mimeType, bytes = entry.bytes)
        }

        Box(modifier = Modifier.fillMaxWidth().weight(1f)) {
            when {
                textPreview != null -> Column(modifier = Modifier.fillMaxSize()) {
                    if (textPreview.truncated) {
                        AttachmentPreviewNotice(
                            title = stringResource(R.string.files_partial_title),
                            message = stringResource(R.string.files_partial_message),
                        )
                    }
                    when {
                        table != null && activeMode == AttachmentActiveMode.TABLE -> {
                            AttachmentDelimitedTableBody(table = table, modifier = Modifier.weight(1f))
                        }
                        activeMode == AttachmentActiveMode.MARKDOWN -> {
                            val body: @Composable () -> Unit = {
                                Box(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .weight(1f)
                                        .background(colors.screen)
                                        .verticalScroll(rememberScrollState())
                                        .padding(16.dp),
                                ) {
                                    RichMarkdownDocument(markdown = textPreview.text)
                                }
                            }
                            if (markdownScope != null) {
                                ProvideRichContent(markdownScope, body)
                            } else {
                                body()
                            }
                        }
                        activeMode == AttachmentActiveMode.HTML -> {
                            LockedDownHtmlView(
                                html = textPreview.text,
                                modifier = Modifier.fillMaxWidth().weight(1f),
                            )
                        }
                        else -> {
                            AttachmentSourceCodeBody(
                                text = textPreview.text,
                                wordWrap = true,
                                modifier = Modifier.weight(1f),
                            )
                        }
                    }
                }

                kind == AttachmentPreviewKind.IMAGE -> AttachmentZoomableImageBody(
                    payload = entryPayload,
                    onRetry = {},
                )

                kind == AttachmentPreviewKind.PDF -> PdfPagesBody(
                    bytes = entry.bytes,
                    loading = false,
                    errorMessage = null,
                    onRetry = {},
                )

                kind == AttachmentPreviewKind.AUDIO -> AudioFilePreviewBody(
                    bytes = entry.bytes,
                    fileName = entry.name,
                    retryKey = audioRetryKey,
                    onRetry = { audioRetryKey++ },
                )

                canOpenExternal -> AttachmentMessageState(
                    title = entry.name,
                    detail = stringResource(R.string.files_zip_entry_open_detail),
                    actionLabel = stringResource(R.string.files_open_in_viewer),
                    actionEnabled = !busy,
                    onAction = openInViewer,
                )

                else -> AttachmentMessageState(
                    title = stringResource(R.string.files_no_preview_title),
                    detail = stringResource(R.string.files_no_app_message),
                    actionLabel = stringResource(R.string.files_save_file),
                    actionEnabled = !busy,
                    onAction = saveEntry,
                )
            }
        }
    }

    alertDialog?.let { (title, message) ->
        AlertDialog(
            onDismissRequest = { alertDialog = null },
            title = { Text(title) },
            text = { Text(message) },
            confirmButton = {
                TextButton(onClick = { alertDialog = null }) {
                    Text(stringResource(R.string.action_ok))
                }
            },
        )
    }
}
