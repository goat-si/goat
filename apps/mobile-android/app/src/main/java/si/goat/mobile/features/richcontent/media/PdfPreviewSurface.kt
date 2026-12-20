package si.goat.mobile.features.richcontent.media

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Share
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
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
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import si.goat.mobile.R
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.core.media.HostMediaPayload
import si.goat.mobile.features.richcontent.RichContentSharing
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/**
 * Full-screen PDF preview dialog (`components/FilePreview.tsx:20-53`, `components/PdfPreview.android.tsx`).
 */
@Composable
internal fun PdfPreviewDialog(
    title: String,
    loadBytes: suspend () -> HostCallResult<HostMediaPayload>,
    onDismiss: () -> Unit,
    sourceUri: String? = null,
    initialPage: Int? = null,
    resolvePreviewArgs: (HostMediaPayload?) -> PdfPreviewArgs = { loaded ->
        buildPdfPreviewArgs(
            payload = loaded,
            fallbackSourceUri = sourceUri,
            explicitInitialPage = initialPage,
        )
    },
    onOpenUrl: ((String) -> Boolean)? = null,
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val colors = GoatTheme.colors
    var retryTick by remember { mutableIntStateOf(0) }
    var loading by remember { mutableStateOf(true) }
    var payload by remember { mutableStateOf<HostMediaPayload?>(null) }
    var loadError by remember { mutableStateOf<String?>(null) }
    var sharing by remember { mutableStateOf(false) }
    var shareError by remember { mutableStateOf<String?>(null) }

    LaunchedEffect(retryTick) {
        loading = true
        loadError = null
        val result = withContext(Dispatchers.IO) { loadBytes() }
        when (result) {
            is HostCallResult.Success -> {
                payload = result.value
                loadError = null
            }
            is HostCallResult.Failure -> {
                payload = null
                loadError = result.error.displayMessage
                    ?: context.getString(R.string.files_pdf_load_error)
            }
        }
        loading = false
    }

    Dialog(
        onDismissRequest = onDismiss,
        properties = DialogProperties(
            usePlatformDefaultWidth = false,
            decorFitsSystemWindows = false,
        ),
    ) {
        BackHandler(enabled = true) { onDismiss() }

        Column(
            modifier = Modifier
                .fillMaxSize()
                .background(colors.card)
                .windowInsetsPadding(WindowInsets.statusBars)
                .windowInsetsPadding(WindowInsets.navigationBars),
        ) {
            // Top bar matching RN PdfDocumentPreview: title + Save or share + Close.
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = GoatTokens.HeaderRowHeight)
                    .padding(horizontal = 12.dp, vertical = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text(
                    text = payload?.name?.ifBlank { title }
                        ?: title.ifBlank { stringResource(R.string.files_type_pdf) },
                    style = MaterialTheme.typography.titleMedium,
                    color = colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier
                        .weight(1f)
                        .padding(start = 4.dp)
                        .semantics { heading() },
                )
                val activePayload = payload
                if (activePayload != null) {
                    IconButton(
                        onClick = {
                            if (sharing) return@IconButton
                            sharing = true
                            scope.launch {
                                val ok = withContext(Dispatchers.IO) {
                                    RichContentSharing.shareBytes(
                                        context = context,
                                        fileName = activePayload.name.ifBlank { title.ifBlank { "document.pdf" } },
                                        mimeType = activePayload.mimeType.ifBlank { "application/pdf" },
                                        bytes = activePayload.bytes,
                                    )
                                }
                                sharing = false
                                if (!ok) shareError = context.getString(R.string.common_please_try_again)
                            }
                        },
                        enabled = !sharing,
                        modifier = Modifier.size(GoatTokens.MinTouchTarget),
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.Share,
                            contentDescription = stringResource(R.string.files_save_or_share),
                            tint = colors.foreground,
                            modifier = Modifier.size(20.dp),
                        )
                    }
                }
                Surface(
                    onClick = onDismiss,
                    shape = RoundedCornerShape(14.dp),
                    color = colors.groupedCard,
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Box(
                        contentAlignment = Alignment.Center,
                        modifier = Modifier.padding(horizontal = 16.dp),
                    ) {
                        Text(
                            text = stringResource(R.string.action_close),
                            style = MaterialTheme.typography.labelLarge,
                            color = colors.foreground,
                        )
                    }
                }
            }

            HorizontalDivider(color = colors.border, thickness = GoatTokens.BorderWidth)

            val pdfArgs = resolvePreviewArgs(payload)
            PdfPagesBody(
                bytes = pdfArgs.bytes,
                loading = loading,
                errorMessage = loadError,
                onRetry = { retryTick++ },
                modifier = Modifier
                    .fillMaxWidth()
                    .weight(1f),
                sourceUri = pdfArgs.sourceUri,
                initialPage = pdfArgs.initialPage,
                onOpenUrl = onOpenUrl,
            )
        }

        shareError?.let { message ->
            AlertDialog(
                onDismissRequest = { shareError = null },
                title = { Text(stringResource(R.string.media_share_file_failed_title)) },
                text = { Text(message) },
                confirmButton = {
                    TextButton(onClick = { shareError = null }) {
                        Text(stringResource(R.string.action_ok))
                    }
                },
            )
        }
    }
}

/**
 * Renders PDF bytes page-by-page using [android.graphics.pdf.PdfRenderer], matching RN's
 * `PdfPreview.android.tsx` loading, error copy, double-tap zoom, external link handling across all
 * supported Android API levels (`PdfRenderer.Page.linkContents` on API 35+, pure-Kotlin PDF
 * annotation reader below API 35), and initial page scroll position.
 */
@Composable
internal fun PdfPagesBody(
    bytes: ByteArray?,
    loading: Boolean,
    errorMessage: String?,
    onRetry: () -> Unit,
    modifier: Modifier = Modifier,
    sourceUri: String? = null,
    initialPage: Int = sourceUri?.let(::pdfInitialPage) ?: 1,
    onOpenUrl: ((String) -> Boolean)? = null,
) {
    val context = LocalContext.current
    val colors = GoatTheme.colors
    var session by remember(bytes) { mutableStateOf<PdfSession?>(null) }
    var renderError by remember(bytes) { mutableStateOf<String?>(null) }
    var openingRenderer by remember(bytes) { mutableStateOf(bytes != null) }
    var closeSignal by remember(bytes) { mutableStateOf<CompletableDeferred<Unit>?>(null) }
    var renderRetryTick by remember(bytes) { mutableIntStateOf(0) }

    LaunchedEffect(bytes, renderRetryTick) {
        if (bytes == null) {
            session = null
            renderError = null
            openingRenderer = false
            closeSignal = null
            return@LaunchedEffect
        }
        openingRenderer = true
        renderError = null
        val holder = createAndroidPdfSessionHolder(context.cacheDir)
        val signal = CompletableDeferred<Unit>()
        closeSignal = signal
        try {
            val openedOk = holder.runWithSession(bytes) { opened ->
                session = opened
                openingRenderer = false
                try {
                    signal.await()
                } finally {
                    if (session === opened) {
                        session = null
                    }
                }
            }
            if (!openedOk) {
                renderError = context.getString(R.string.files_pdf_render_error)
                openingRenderer = false
            }
        } catch (cancel: CancellationException) {
            throw cancel
        } catch (_: Throwable) {
            renderError = context.getString(R.string.files_pdf_render_error)
            openingRenderer = false
        } finally {
            if (closeSignal === signal) {
                closeSignal = null
            }
        }
    }

    val effectiveError = errorMessage ?: renderError
    when {
        effectiveError != null -> {
            Column(
                modifier = modifier
                    .fillMaxSize()
                    .background(colors.card),
                verticalArrangement = Arrangement.spacedBy(16.dp),
            ) {
                Surface(
                    color = colors.warningSurface,
                    border = BorderStroke(GoatTokens.BorderWidth, colors.warningBorder),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Column(
                        modifier = Modifier.padding(horizontal = 16.dp, vertical = 10.dp),
                        verticalArrangement = Arrangement.spacedBy(2.dp),
                    ) {
                        Text(
                            text = stringResource(R.string.files_pdf_load_failed_title).uppercase(),
                            style = MaterialTheme.typography.labelSmall.copy(fontWeight = FontWeight.Bold),
                            color = colors.warning,
                        )
                        Text(
                            text = effectiveError,
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.warning,
                        )
                    }
                }
                Box(
                    modifier = Modifier.fillMaxWidth(),
                    contentAlignment = Alignment.Center,
                ) {
                    Button(
                        onClick = {
                            renderRetryTick++
                            onRetry()
                        },
                        shape = RoundedCornerShape(GoatTokens.CardRadius),
                        colors = ButtonDefaults.buttonColors(
                            containerColor = colors.primary,
                            contentColor = colors.onPrimary,
                        ),
                        modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                    ) {
                        Text(stringResource(R.string.action_try_again))
                    }
                }
            }
        }
        loading || openingRenderer || session == null -> {
            Column(
                modifier = modifier
                    .fillMaxSize()
                    .background(colors.card)
                    .padding(24.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(12.dp, Alignment.CenterVertically),
            ) {
                CircularProgressIndicator(
                    color = colors.foreground,
                    strokeWidth = 2.dp,
                    modifier = Modifier.size(28.dp),
                )
                Text(
                    text = stringResource(R.string.files_pdf_loading),
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                    textAlign = TextAlign.Center,
                )
            }
        }
        else -> {
            val activeSession = session!!
            Column(modifier) {
                if (activeSession.linksIncomplete) PdfLinksUnavailableNotice()
                PdfZoomablePageList(
                    session = activeSession,
                    sourceUri = sourceUri,
                    initialPage = initialPage,
                    onRenderError = {
                        renderError = context.getString(R.string.files_pdf_render_error)
                        closeSignal?.complete(Unit)
                    },
                    modifier = Modifier.weight(1f),
                    onOpenUrl = onOpenUrl,
                )
            }
        }
    }
}

@Composable
private fun PdfLinksUnavailableNotice() {
    val colors = GoatTheme.colors
    Text(
        text = stringResource(R.string.files_pdf_links_unavailable),
        style = MaterialTheme.typography.bodySmall,
        color = colors.foregroundMuted,
        modifier = Modifier
            .fillMaxWidth()
            .background(colors.groupedCard)
            .padding(horizontal = 16.dp, vertical = 10.dp)
            .semantics { liveRegion = LiveRegionMode.Polite },
    )
}
