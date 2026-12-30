package si.goat.mobile.features.richcontent.livehtml

import androidx.annotation.StringRes
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatFeedbackBanner
import si.goat.mobile.designsystem.components.GoatSelectionContainer
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.theme.GoatType
import si.goat.mobile.features.richcontent.Wave2LiveHtmlRenderMode
import si.goat.mobile.features.richcontent.Wave2LiveHtmlSurface

/**
 * Finished HTML that fills the space it is given and scrolls by itself, without a card around it. With [document] it is a page
 * of its own, loaded as written, or an SVG. Otherwise it is a fragment and gets the styles and theme a visual in a chat has.
 * The caller checks [exceedsLiveVisualLimit] first and shows [LiveVisualTooLargeNotice] instead.
 */
@Composable
fun LiveVisualDocument(
    id: String,
    html: String,
    document: Wave2LiveHtmlRenderMode?,
    title: String,
    modifier: Modifier = Modifier,
) {
    val context = LocalContext.current
    val colors = GoatTheme.colors
    val fontScale = LocalDensity.current.fontScale
    val reducedMotion = remember(context) { readSystemReducedMotion(context) }
    val theme = remember(colors, fontScale, reducedMotion) {
        mobileHtmlRenderTheme(colors = colors, fontScale = fontScale, reducedMotion = reducedMotion)
    }
    val stopped = stringResource(R.string.rich_live_visual_process_terminated)
    var error by remember(id, html) { mutableStateOf<LiveVisualRuntimeError?>(null) }
    var errorsHidden by remember(id, html) { mutableStateOf(false) }

    Box(modifier = modifier) {
        key(id, html) {
            LiveVisualWebViewSurface(
                html = html,
                isFinal = true,
                title = resolveLiveVisualTitle(title, context.resources),
                theme = theme,
                fullscreen = true,
                compact = false,
                visible = true,
                surface = Wave2LiveHtmlSurface.ARTIFACT_DOCUMENT,
                document = document,
                onError = {
                    // The renderer is gone for good: this is shown even when an earlier error was closed.
                    if (it.message == stopped) errorsHidden = false
                    error = errorToShow(error, it, stopped)
                },
            )
        }
        error?.takeUnless { errorsHidden }?.let {
            LiveVisualErrorBanner(
                errorMessage = it.message,
                onRequestFix = null,
                onDismiss = { errorsHidden = true },
                modifier = Modifier.align(Alignment.BottomCenter).padding(12.dp),
            )
        }
    }
}

/** The first error explains the most, except that a refused script explains the errors it causes, and a dead page all others. */
internal fun errorToShow(shown: LiveVisualRuntimeError?, next: LiveVisualRuntimeError, stopped: String): LiveVisualRuntimeError = when {
    shown == null || next.message == stopped -> next
    shown.message == stopped || shown.kind == LiveVisualErrorKind.SCRIPT -> shown
    next.kind == LiveVisualErrorKind.SCRIPT -> next
    else -> shown
}

@StringRes
private fun sizeUnit(maxBytes: Int): Int = if (maxBytes >= 1024 * 1024) R.string.b25_a9_size_mb else R.string.b25_a9_size_kb

/** Shown in place of HTML over [maxBytes]. Nothing is cut: the whole text is one tap away. */
@Composable
fun LiveVisualTooLargeNotice(maxBytes: Int, onShowSource: () -> Unit, modifier: Modifier = Modifier) {
    val amount = if (maxBytes >= 1024 * 1024) maxBytes / (1024 * 1024) else maxBytes / 1024
    GoatFeedbackBanner(
        message = stringResource(R.string.b25_a9_too_large, stringResource(sizeUnit(maxBytes), amount)),
        actionLabel = stringResource(R.string.files_mode_source),
        onAction = onShowSource,
        modifier = modifier,
    )
}

/** A chat visual over its limit: its title, the notice, and the whole source on a sheet. */
@Composable
internal fun LiveVisualTooLargeCard(html: String, title: String, maxBytes: Int, modifier: Modifier = Modifier) {
    var sourceOpen by remember { mutableStateOf(false) }
    Column(modifier = modifier.fillMaxWidth().padding(vertical = 8.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Text(title, style = GoatType.Caption, color = GoatTheme.colors.foregroundMuted, maxLines = 1, overflow = TextOverflow.Ellipsis)
        LiveVisualTooLargeNotice(maxBytes = maxBytes, onShowSource = { sourceOpen = true })
    }
    if (sourceOpen) {
        LiveVisualFullscreenDialog(resolvedTitle = title, onDismiss = { sourceOpen = false }) { LongSourceText(html) }
    }
}

/** Text above this many characters is shown line by line. One layout of all of it would stop the app for seconds. */
const val LONG_SOURCE_CHARS: Int = 64 * 1024

private const val SOURCE_PIECE_CHARS = 1_000

/** A part of one line of a source text. [number] is set on the first part of the line. */
internal class SourcePiece(val number: Int?, val start: Int, val end: Int)

/** Splits [text] into its lines, and a very long line into parts, without copying it. */
internal fun sourcePieces(text: String): List<SourcePiece> = buildList {
    var line = 1
    var start = 0
    while (start <= text.length) {
        val newline = text.indexOf('\n', start).let { if (it < 0) text.length else it }
        var from = start
        do {
            var to = minOf(newline, from + SOURCE_PIECE_CHARS)
            if (to < newline && text[to].isLowSurrogate() && text[to - 1].isHighSurrogate()) to -= 1
            add(SourcePiece(if (from == start) line else null, from, to))
            from = to
        } while (from < newline)
        start = newline + 1
        line += 1
    }
}

/** A source text of any length. Only the lines on screen are laid out. */
@Composable
fun LongSourceText(text: String, modifier: Modifier = Modifier) {
    val colors = GoatTheme.colors
    val pieces = remember(text) { sourcePieces(text) }
    val digits = remember(pieces) { pieces.last { it.number != null }.number.toString().length }
    GoatSelectionContainer(modifier = modifier) {
        LazyColumn(modifier = Modifier.fillMaxSize(), contentPadding = PaddingValues(16.dp)) {
            items(pieces) { piece ->
                Row(modifier = Modifier.fillMaxWidth()) {
                    Text(
                        text = (piece.number?.toString() ?: "").padStart(digits),
                        style = GoatTokens.MonoStyle,
                        color = colors.foregroundTertiary,
                        textAlign = TextAlign.End,
                        modifier = Modifier.padding(end = 14.dp).clearAndSetSemantics {},
                    )
                    Text(
                        text = text.substring(piece.start, piece.end).removeSuffix("\r"),
                        style = GoatTokens.MonoStyle,
                        color = colors.foreground,
                        modifier = Modifier.weight(1f),
                    )
                }
            }
        }
    }
}
