package si.goat.mobile.features.richcontent.media

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import si.goat.mobile.core.GoatRichContentHost
import si.goat.mobile.core.HostCallResult
import si.goat.mobile.core.HostMediaPayload
import si.goat.mobile.features.richcontent.ProvideRichContent
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.features.richcontent.RichContentSharing
import si.goat.mobile.features.richcontent.markdown.RichMarkdownDocument
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

private data class LoadedAttachmentDocument(
    val payload: HostMediaPayload,
    val kind: AttachmentPreviewKind,
    val textContent: DecodedTextPreview?,
    val table: DelimitedTable?,
)

private sealed interface ExternalViewerState {
    data object Idle : ExternalViewerState
    data object Opening : ExternalViewerState
    data object HandedOff : ExternalViewerState
    data class Unavailable(val message: String, val noHandler: Boolean) : ExternalViewerState
}

/**
 * Native Android `ThreadAttachment` route screen matching RN `features/files/AttachmentFileScreen.tsx`,
 * `FileModeSwitch.tsx`, `ZipArchiveView.tsx`, `AudioFilePreview.tsx`, and `AttachmentDocumentBody.tsx`.
 */
@Composable
fun AttachmentFileScreen(
    route: GoatRoute.ThreadAttachment,
    host: GoatRichContentHost,
    modifier: Modifier = Modifier,
) {
    val markdownScope = remember(host, route.ref) {
        RichContentScope(
            host = host,
            environmentId = route.ref.environmentId,
            threadId = route.ref.threadId,
            machineLabel = "",
        )
    }
    AttachmentFileScreenContent(
        routeKey = route,
        isDraft = false,
        loadPayload = {
            host.loadThreadAttachment(
                environmentId = route.ref.environmentId,
                threadId = route.ref.threadId,
                attachmentId = route.attachmentId,
            )
        },
        markdownScope = markdownScope,
        canPasteInlineFromSource = { false },
        onPasteInline = { PasteInlineResult.Unavailable },
        onRemoveFromDraft = null,
        modifier = modifier,
    )
}

/**
 * Native Android `NewTaskAttachment` route screen (`new/draft/attachments/:attachmentId`,
 * RN `Stack.tsx:879-883`) backed by lane A9's [NewTaskAttachmentSource].
 */
@Composable
fun AttachmentFileScreen(
    route: GoatRoute.NewTaskAttachment,
    source: NewTaskAttachmentSource,
    modifier: Modifier = Modifier,
) {
    AttachmentFileScreenContent(
        routeKey = route,
        isDraft = true,
        loadPayload = { source.load(route.attachmentId) },
        markdownScope = null,
        canPasteInlineFromSource = { source.canPasteInline(route.attachmentId) },
        onPasteInline = { text -> source.pasteInline(route.attachmentId, text) },
        onRemoveFromDraft = { source.removeFromDraft(route.attachmentId) },
        modifier = modifier,
    )
}

@Composable
private fun AttachmentFileScreenContent(
    routeKey: Any,
    isDraft: Boolean,
    loadPayload: suspend () -> HostCallResult<HostMediaPayload>,
    markdownScope: RichContentScope?,
    canPasteInlineFromSource: () -> Boolean,
    onPasteInline: (String) -> PasteInlineResult,
    onRemoveFromDraft: (() -> Unit)?,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val context = LocalContext.current
    val navigator = LocalGoatNavigator.current
    val dispatchers = LocalAttachmentDispatchers.current
    val coroutineScope = rememberCoroutineScope()

    var retryRevision by remember(routeKey) { mutableIntStateOf(0) }
    var audioRetryKey by remember(routeKey) { mutableIntStateOf(0) }
    var externalRetryKey by remember(routeKey) { mutableIntStateOf(0) }
    var loading by remember(routeKey) { mutableStateOf(true) }
    var loadError by remember(routeKey) { mutableStateOf<String?>(null) }
    var document by remember(routeKey) { mutableStateOf<LoadedAttachmentDocument?>(null) }

    var rendered by remember(routeKey) { mutableStateOf(true) }
    var wordWrap by remember(routeKey) { mutableStateOf(true) }
    var menuExpanded by remember { mutableStateOf(false) }
    var sharing by remember { mutableStateOf(false) }
    var openingViewer by remember { mutableStateOf(false) }
    var externalState by remember(routeKey) { mutableStateOf<ExternalViewerState>(ExternalViewerState.Idle) }
    var alertDialog by remember { mutableStateOf<Pair<String, String>?>(null) }

    BackHandler(enabled = true) { navigator.goBack() }

    LaunchedEffect(routeKey, retryRevision) {
        loading = true
        loadError = null
        externalState = ExternalViewerState.Idle
        val result = withContext(dispatchers.io) { loadPayload() }
        when (result) {
            is HostCallResult.Failure -> {
                document = null
                loadError = result.error.displayMessage ?: "The attachment is unavailable."
            }
            is HostCallResult.Success -> {
                val payload = result.value
                val parsed = withContext(dispatchers.default) {
                    val kind = classifyAttachmentPreviewKind(payload.name, payload.mimeType)
                    val isTextBased = kind == AttachmentPreviewKind.TEXT ||
                        kind == AttachmentPreviewKind.MARKDOWN ||
                        kind == AttachmentPreviewKind.HTML
                    val textPreview = if (isTextBased) decodeTextPreview(payload.bytes) else null
                    val delimiter = attachmentDelimiter(payload.name, payload.mimeType)
                    val table = if (textPreview != null && delimiter != null) {
                        parseDelimitedPreview(textPreview.text, delimiter)
                    } else {
                        null
                    }
                    LoadedAttachmentDocument(
                        payload = payload,
                        kind = kind,
                        textContent = textPreview,
                        table = table,
                    )
                }
                document = parsed
                loadError = null
            }
        }
        loading = false
    }

    val activeDoc = document
    val payload = activeDoc?.payload
    val fileName = payload?.name?.ifBlank { "Attachment" } ?: "Attachment"
    val sizeBytes = payload?.bytes?.size?.toLong() ?: 0L
    val subtitle = buildAttachmentSubtitle(isDraft = isDraft, sizeBytes = sizeBytes)

    val triggerShare: () -> Unit = {
        val currentPayload = payload
        if (currentPayload != null && !sharing) {
            sharing = true
            coroutineScope.launch {
                val ok = withContext(dispatchers.io) {
                    RichContentSharing.shareBytes(
                        context = context,
                        fileName = currentPayload.name.ifBlank { "attachment" },
                        mimeType = currentPayload.mimeType.ifBlank { "application/octet-stream" },
                        bytes = currentPayload.bytes,
                    )
                }
                sharing = false
                if (!ok) {
                    alertDialog = "Could not share file" to "Please try again."
                }
            }
        }
    }

    val handleRemoveFromDraft: (() -> Unit)? = if (isDraft && onRemoveFromDraft != null) {
        {
            onRemoveFromDraft()
            navigator.goBack()
        }
    } else {
        null
    }

    if (loadError == null &&
        activeDoc != null &&
        payload != null &&
        activeDoc.kind == AttachmentPreviewKind.ARCHIVE &&
        isZipFile(payload.name, payload.mimeType)
    ) {
        ZipArchiveScreenBody(
            payload = payload,
            fallbackSubtitle = subtitle,
            markdownScope = markdownScope,
            onBack = { navigator.goBack() },
            onSaveZip = triggerShare,
            onRemoveFromDraft = handleRemoveFromDraft,
            modifier = modifier,
        )
        alertDialog?.let { (title, message) ->
            AlertDialog(
                onDismissRequest = { alertDialog = null },
                title = { Text(title) },
                text = { Text(message) },
                confirmButton = { TextButton(onClick = { alertDialog = null }) { Text("OK") } },
            )
        }
        return
    }

    val canOpenInViewer = remember(context, payload?.mimeType) {
        payload != null && AttachmentFileViewer.canOpenInFileViewer(context, payload.mimeType)
    }
    val autoExternalViewer = activeDoc != null &&
        payload != null &&
        shouldAutoOpenExternalViewer(activeDoc.kind, payload.name, payload.mimeType)

    LaunchedEffect(payload, autoExternalViewer, externalRetryKey) {
        if (!autoExternalViewer || payload == null) return@LaunchedEffect
        externalState = ExternalViewerState.Opening
        if (!AttachmentFileViewer.canOpenInFileViewer(context, payload.mimeType)) {
            externalState = ExternalViewerState.Unavailable(
                message = AttachmentFileViewer.NO_APP_MESSAGE,
                noHandler = true,
            )
            return@LaunchedEffect
        }
        val uriResult = withContext(dispatchers.io) {
            runCatching {
                AttachmentFileViewer.prepareContentUri(
                    context = context,
                    fileName = payload.name.ifBlank { "attachment" },
                    bytes = payload.bytes,
                )
            }
        }
        val openResult = uriResult.fold(
            onSuccess = { uri -> AttachmentFileViewer.launchContentUri(context, uri, payload.mimeType) },
            onFailure = { error -> ExternalViewerOpenResult.Failed(AttachmentFileViewer.nativeViewerErrorMessage(error)) },
        )
        externalState = when (openResult) {
            ExternalViewerOpenResult.Opened -> ExternalViewerState.HandedOff
            is ExternalViewerOpenResult.NoHandler -> ExternalViewerState.Unavailable(openResult.message, noHandler = true)
            is ExternalViewerOpenResult.Failed -> ExternalViewerState.Unavailable(openResult.message, noHandler = false)
        }
    }

    val triggerOpenInViewer: () -> Unit = {
        val currentPayload = payload
        if (currentPayload != null && !openingViewer && canOpenInViewer) {
            if (autoExternalViewer) {
                externalRetryKey++
            } else {
                openingViewer = true
                coroutineScope.launch {
                    val uriResult = withContext(dispatchers.io) {
                        runCatching {
                            AttachmentFileViewer.prepareContentUri(
                                context = context,
                                fileName = currentPayload.name.ifBlank { "attachment" },
                                bytes = currentPayload.bytes,
                            )
                        }
                    }
                    val openResult = uriResult.fold(
                        onSuccess = { uri -> AttachmentFileViewer.launchContentUri(context, uri, currentPayload.mimeType) },
                        onFailure = { error -> ExternalViewerOpenResult.Failed(AttachmentFileViewer.nativeViewerErrorMessage(error)) },
                    )
                    openingViewer = false
                    when (openResult) {
                        ExternalViewerOpenResult.Opened -> Unit
                        is ExternalViewerOpenResult.NoHandler -> alertDialog = "Could not open document" to openResult.message
                        is ExternalViewerOpenResult.Failed -> alertDialog = "Could not open document" to openResult.message
                    }
                }
            }
        }
    }

    val (renderedMode, activeMode) = if (activeDoc != null) {
        resolveAttachmentPresentation(activeDoc.kind, activeDoc.table != null, rendered)
    } else {
        null to AttachmentActiveMode.SOURCE
    }
    val showModeSwitch = renderedMode == AttachmentRenderedMode.MARKDOWN ||
        renderedMode == AttachmentRenderedMode.HTML

    val canPasteInline = shouldShowPasteInlineAction(
        isDraft = isDraft,
        sourceSupportsPasteInline = if (isDraft) canPasteInlineFromSource() else false,
        textPreview = activeDoc?.textContent,
    )
    val menuActions = remember(isDraft, canPasteInline, renderedMode, activeMode, activeDoc?.textContent, canOpenInViewer) {
        resolveAttachmentMenuActions(
            isDraft = isDraft,
            canPasteInline = canPasteInline,
            renderedMode = renderedMode,
            activeMode = activeMode,
            hasTextContent = activeDoc?.textContent != null,
            canOpenInViewer = canOpenInViewer,
        )
    }

    val handlePasteInline: () -> Unit = {
        val text = activeDoc?.textContent?.takeIf { !it.truncated }?.text
        if (text != null) {
            when (onPasteInline(text)) {
                PasteInlineResult.Pasted -> navigator.goBack()
                PasteInlineResult.ExceedsInputLimit -> {
                    alertDialog = "Cannot paste inline" to
                        "Unwrapping this pasted text would exceed the message character limit."
                }
                PasteInlineResult.Unavailable -> Unit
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
            title = fileName,
            subtitle = subtitle,
            onBack = { navigator.goBack() },
            trailing = {
                if (activeDoc != null && payload != null) {
                    AttachmentOverflowMenu(
                        expanded = menuExpanded,
                        onExpandedChange = { menuExpanded = it },
                        actions = menuActions,
                        renderedMode = renderedMode,
                        activeMode = activeMode,
                        wordWrap = wordWrap,
                        textTruncated = activeDoc.textContent?.truncated == true,
                        sharing = sharing,
                        openingViewer = openingViewer,
                        onPasteInline = handlePasteInline,
                        onSelectRendered = { rendered = it },
                        onToggleWordWrap = { wordWrap = !wordWrap },
                        onCopy = {
                            activeDoc.textContent?.let { content ->
                                RichContentSharing.copyText(context = context, text = content.text, label = fileName)
                            }
                        },
                        onShare = triggerShare,
                        onOpenInViewer = triggerOpenInViewer,
                        onRemoveFromDraft = { handleRemoveFromDraft?.invoke() },
                    )
                }
            },
        )

        HorizontalDivider(color = colors.border, thickness = GoatTokens.BorderWidth)

        if (showModeSwitch) {
            AttachmentModeSwitch(rendered = rendered, onChange = { rendered = it })
        }

        Box(modifier = Modifier.fillMaxWidth().weight(1f)) {
            when {
                loadError != null -> AttachmentMessageState(
                    title = "File unavailable",
                    detail = loadError!!,
                    actionLabel = "Try again",
                    onAction = { retryRevision++ },
                )

                loading || activeDoc == null || payload == null -> {
                    AttachmentLoadingState(message = "Loading file\u2026")
                }

                activeDoc.textContent != null -> {
                    val content = activeDoc.textContent
                    Column(modifier = Modifier.fillMaxSize()) {
                        if (content.truncated) {
                            AttachmentPreviewNotice(
                                title = "Partial file",
                                message = "Preview limited to the first 1 MB. Save or share the file to read it in full.",
                            )
                        }
                        when {
                            activeDoc.table != null && activeMode == AttachmentActiveMode.TABLE -> {
                                AttachmentDelimitedTableBody(table = activeDoc.table, modifier = Modifier.weight(1f))
                            }
                            activeMode == AttachmentActiveMode.MARKDOWN -> {
                                val markdownBody: @Composable () -> Unit = {
                                    Box(
                                        modifier = Modifier
                                            .fillMaxWidth()
                                            .weight(1f)
                                            .background(colors.screen)
                                            .verticalScroll(rememberScrollState())
                                            .padding(16.dp),
                                    ) {
                                        RichMarkdownDocument(markdown = content.text)
                                    }
                                }
                                if (markdownScope != null) ProvideRichContent(markdownScope, markdownBody) else markdownBody()
                            }
                            activeMode == AttachmentActiveMode.HTML -> {
                                LockedDownHtmlView(html = content.text, modifier = Modifier.fillMaxWidth().weight(1f))
                            }
                            else -> {
                                AttachmentSourceCodeBody(text = content.text, wordWrap = wordWrap, modifier = Modifier.weight(1f))
                            }
                        }
                    }
                }

                activeDoc.kind == AttachmentPreviewKind.IMAGE -> AttachmentZoomableImageBody(
                    payload = payload,
                    onRetry = { retryRevision++ },
                )

                activeDoc.kind == AttachmentPreviewKind.PDF -> {
                    val pdfArgs = buildPdfPreviewArgs(payload)
                    PdfPagesBody(
                        bytes = pdfArgs.bytes,
                        loading = false,
                        errorMessage = null,
                        onRetry = { retryRevision++ },
                        sourceUri = pdfArgs.sourceUri,
                        initialPage = pdfArgs.initialPage,
                    )
                }

                activeDoc.kind == AttachmentPreviewKind.AUDIO -> AudioFilePreviewBody(
                    bytes = payload.bytes,
                    fileName = fileName,
                    retryKey = audioRetryKey,
                    onRetry = { audioRetryKey++ },
                )

                autoExternalViewer -> when (val ext = externalState) {
                    ExternalViewerState.Idle,
                    ExternalViewerState.Opening,
                    -> AttachmentLoadingState(message = "Opening in file viewer\u2026")

                    ExternalViewerState.HandedOff -> AttachmentMessageState(
                        title = fileName,
                        detail = "Open it in the file viewer or save or share it.",
                        actionLabel = if (canOpenInViewer) "Open in file viewer" else "Save or share",
                        actionEnabled = if (canOpenInViewer) !openingViewer else !sharing,
                        onAction = if (canOpenInViewer) triggerOpenInViewer else triggerShare,
                    )

                    is ExternalViewerState.Unavailable -> {
                        val canRetryViewer = !ext.noHandler && canOpenInViewer
                        AttachmentMessageState(
                            title = "No preview for this file",
                            detail = ext.message,
                            actionLabel = when {
                                canRetryViewer -> "Try again"
                                sharing -> "Opening share sheet\u2026"
                                else -> "Save or share"
                            },
                            actionEnabled = if (canRetryViewer) !openingViewer else !sharing,
                            onAction = if (canRetryViewer) triggerOpenInViewer else triggerShare,
                        )
                    }
                }

                else -> AttachmentMessageState(
                    title = "No preview for this file",
                    detail = AttachmentFileViewer.NO_APP_MESSAGE,
                    actionLabel = if (sharing) "Opening share sheet\u2026" else "Save or share",
                    actionEnabled = !sharing,
                    onAction = triggerShare,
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
                TextButton(onClick = { alertDialog = null }) { Text("OK") }
            },
        )
    }
}
