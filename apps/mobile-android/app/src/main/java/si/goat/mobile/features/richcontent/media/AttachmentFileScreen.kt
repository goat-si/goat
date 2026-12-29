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
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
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
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import si.goat.mobile.R
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.core.media.HostMediaPayload
import si.goat.mobile.designsystem.components.CLIPBOARD_WHOLE_FILE
import si.goat.mobile.designsystem.components.copyText
import si.goat.mobile.features.richcontent.ProvideRichContent
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.features.richcontent.RichContentSharing
import si.goat.mobile.features.richcontent.markdown.RichMarkdownDocument
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.theme.GoatTheme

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
    draftTarget: AttachmentDraftTarget? = null,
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
        routeName = route.fileName,
        routeSizeBytes = route.sizeBytes,
        draftTarget = draftTarget,
        loadPayload = {
            host.loadThreadAttachment(
                environmentId = route.ref.environmentId,
                threadId = route.ref.threadId,
                attachmentId = route.attachmentId,
            ).named(route.fileName)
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
        routeName = route.fileName,
        routeSizeBytes = route.sizeBytes,
        draftTarget = source.draftTarget,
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
    routeName: String?,
    routeSizeBytes: Long?,
    draftTarget: AttachmentDraftTarget?,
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
    var wordWrap by remember(routeKey) { mutableStateOf(false) }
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
                loadError = result.error.displayMessage
                    ?: context.getString(R.string.media_attachment_unavailable)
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
    val defaultAttachmentTitle = stringResource(R.string.files_attachment_default_title)
    val header = resolveAttachmentHeader(
        payloadName = payload?.name,
        payloadSizeBytes = payload?.bytes?.size?.toLong(),
        routeName = routeName,
        routeSizeBytes = routeSizeBytes,
        defaultTitle = defaultAttachmentTitle,
    )
    val fileName = header.name
    val sizeBytes = header.sizeBytes
    val subtitle = buildAttachmentSubtitle(isDraft = isDraft, sizeBytes = sizeBytes, resources = context.resources)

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
                    alertDialog = context.getString(R.string.media_share_file_failed_title) to
                        context.getString(R.string.common_please_try_again)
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
            draftTarget = draftTarget,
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
                confirmButton = {
                    TextButton(onClick = { alertDialog = null }) {
                        Text(stringResource(R.string.action_ok))
                    }
                },
            )
        }
        return
    }

    val canOpenInViewer = remember(context, payload?.mimeType) {
        payload != null && AttachmentFileViewer.canOpenInFileViewer(context, AttachmentFileViewer.viewerMimeType(payload.name, payload.mimeType))
    }
    val autoExternalViewer = activeDoc != null &&
        payload != null &&
        shouldAutoOpenExternalViewer(activeDoc.kind, payload.name, payload.mimeType)

    LaunchedEffect(payload, autoExternalViewer, externalRetryKey) {
        if (!autoExternalViewer || payload == null) return@LaunchedEffect
        externalState = ExternalViewerState.Opening
        if (!AttachmentFileViewer.canOpenInFileViewer(context, AttachmentFileViewer.viewerMimeType(payload.name, payload.mimeType))) {
            externalState = ExternalViewerState.Unavailable(
                message = AttachmentFileViewer.noAppMessage(context.resources),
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
            onSuccess = { uri -> AttachmentFileViewer.launchContentUri(context, uri, AttachmentFileViewer.viewerMimeType(payload.name, payload.mimeType)) },
            onFailure = { error ->
                ExternalViewerOpenResult.Failed(
                    AttachmentFileViewer.nativeViewerErrorMessage(error, context.resources),
                )
            },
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
                        onSuccess = { uri -> AttachmentFileViewer.launchContentUri(context, uri, AttachmentFileViewer.viewerMimeType(currentPayload.name, currentPayload.mimeType)) },
                        onFailure = { error ->
                            ExternalViewerOpenResult.Failed(
                                AttachmentFileViewer.nativeViewerErrorMessage(error, context.resources),
                            )
                        },
                    )
                    openingViewer = false
                    val openFailedTitle = context.getString(R.string.files_open_document_failed_title)
                    when (openResult) {
                        ExternalViewerOpenResult.Opened -> Unit
                        is ExternalViewerOpenResult.NoHandler -> alertDialog = openFailedTitle to openResult.message
                        is ExternalViewerOpenResult.Failed -> alertDialog = openFailedTitle to openResult.message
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
                    alertDialog = context.getString(R.string.files_cannot_paste_inline_title) to
                        context.getString(R.string.files_cannot_paste_inline_message)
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
                                context.copyText(fileName, content.text, maxBytes = CLIPBOARD_WHOLE_FILE)
                            }
                        },
                        onShare = triggerShare,
                        onOpenInViewer = triggerOpenInViewer,
                        onRemoveFromDraft = { handleRemoveFromDraft?.invoke() },
                    )
                }
            },
        )

        if (showModeSwitch) {
            AttachmentModeSwitch(rendered = rendered, onChange = { rendered = it })
        }

        Box(modifier = Modifier.fillMaxWidth().weight(1f)) {
            when {
                loadError != null -> AttachmentMessageState(
                    title = stringResource(R.string.files_unavailable_title),
                    detail = loadError!!,
                    actionLabel = stringResource(R.string.action_try_again),
                    onAction = { retryRevision++ },
                )

                loading || activeDoc == null || payload == null -> {
                    AttachmentLoadingState(message = stringResource(R.string.files_loading))
                }

                activeDoc.textContent != null -> {
                    val content = activeDoc.textContent
                    Column(modifier = Modifier.fillMaxSize()) {
                        if (content.truncated) {
                            AttachmentPreviewNotice(
                                title = stringResource(R.string.files_partial_title),
                                message = stringResource(R.string.files_partial_message),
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
                                            .padding(18.dp),
                                        contentAlignment = Alignment.TopCenter,
                                    ) {
                                        RichMarkdownDocument(
                                            markdown = content.text,
                                            modifier = Modifier
                                                .fillMaxWidth()
                                                .widthIn(max = 760.dp),
                                        )
                                    }
                                }
                                if (markdownScope != null) ProvideRichContent(markdownScope, markdownBody) else markdownBody()
                            }
                            activeMode == AttachmentActiveMode.HTML -> {
                                LockedDownHtmlView(html = content.text, modifier = Modifier.fillMaxWidth().weight(1f))
                            }
                            else -> {
                                AttachmentSourceCodeBody(
                                    text = content.text,
                                    wordWrap = wordWrap,
                                    fileName = fileName,
                                    modifier = Modifier.weight(1f),
                                )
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
                    -> AttachmentLoadingState(message = stringResource(R.string.files_opening_in_viewer))

                    ExternalViewerState.HandedOff -> AttachmentMessageState(
                        title = fileName,
                        detail = stringResource(R.string.files_handed_off_detail),
                        actionLabel = stringResource(
                            if (canOpenInViewer) R.string.files_open_in_viewer else R.string.files_save_or_share,
                        ),
                        actionEnabled = if (canOpenInViewer) !openingViewer else !sharing,
                        onAction = if (canOpenInViewer) triggerOpenInViewer else triggerShare,
                    )

                    is ExternalViewerState.Unavailable -> {
                        val canRetryViewer = !ext.noHandler && canOpenInViewer
                        AttachmentMessageState(
                            title = stringResource(R.string.files_no_preview_title),
                            detail = ext.message,
                            actionLabel = stringResource(
                                when {
                                    canRetryViewer -> R.string.action_try_again
                                    sharing -> R.string.files_opening_share_sheet
                                    else -> R.string.files_save_or_share
                                },
                            ),
                            actionEnabled = if (canRetryViewer) !openingViewer else !sharing,
                            onAction = if (canRetryViewer) triggerOpenInViewer else triggerShare,
                        )
                    }
                }

                else -> AttachmentMessageState(
                    title = stringResource(R.string.files_no_preview_title),
                    detail = stringResource(R.string.files_no_app_message),
                    actionLabel = stringResource(
                        if (sharing) R.string.files_opening_share_sheet else R.string.files_save_or_share,
                    ),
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
                TextButton(onClick = { alertDialog = null }) {
                    Text(stringResource(R.string.action_ok))
                }
            },
        )
    }
}
