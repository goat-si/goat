package si.goat.mobile.features.quotes

import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.snap
import androidx.compose.animation.core.tween
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Stable
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import si.goat.mobile.R
import si.goat.mobile.core.ffi.QuotedMessage
import si.goat.mobile.designsystem.components.GoatModalSheet
import si.goat.mobile.designsystem.components.GoatSelectionContainer
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatType

/** The row somebody was just taken to. It stands out for a moment. */
@Stable
internal class QuoteHighlight(val reducesMotion: Boolean) {
    var rowId: String? by mutableStateOf(null)
}

internal val LocalQuoteHighlight = staticCompositionLocalOf<QuoteHighlight?> { null }

/** Tones the row [id] while it is the original somebody asked for. Without system animations the tone comes and goes at once. */
@Composable
internal fun Modifier.quoteHighlight(id: String): Modifier {
    val highlight = LocalQuoteHighlight.current ?: return this
    val isLit by remember(highlight, id) { derivedStateOf { highlight.rowId == id } }
    val strength by animateFloatAsState(if (isLit) 1f else 0f, if (highlight.reducesMotion) snap() else tween(FADE_MS), label = "quote-original")
    val tone = GoatTheme.colors.foreground
    return drawBehind {
        if (strength > 0f) drawRoundRect(tone, cornerRadius = CornerRadius(HighlightRadius.toPx()), alpha = strength * TONE_ALPHA)
    }
}

private const val FADE_MS = 180
private const val TONE_ALPHA = 0.08f
private const val HIGHLIGHT_MS = 1_600L
private val HighlightRadius = 18.dp

/** True when the quote names another thread than [threadId], or a machine that is not one of [machineIds]. */
internal fun QuotedMessage.isFromElsewhere(threadId: String, machineIds: Set<String>): Boolean =
    (sourceThreadId != null && sourceThreadId != threadId) || (sourceMachineId != null && sourceMachineId !in machineIds)

/**
 * Takes somebody from a quote to its original. [reveal] scrolls to the message the computer calls by that id and answers with its row,
 * or null when the conversation does not show it. The stored words open in a sheet then.
 */
@Stable
internal class QuoteOriginals(
    private val scope: CoroutineScope,
    val highlight: QuoteHighlight,
    private val isElsewhere: (QuotedMessage) -> Boolean,
    private val reveal: suspend (messageId: String) -> String?,
) {
    var inSheet: QuotedMessage? by mutableStateOf(null)
        private set
    private var job: Job? = null

    fun open(quote: QuotedMessage) {
        job?.cancel()
        highlight.rowId = null
        job = scope.launch {
            val row = quote.messageId?.takeUnless { isElsewhere(quote) }?.let { reveal(it) }
            if (row == null) {
                inSheet = quote
            } else {
                highlight.rowId = row
                delay(HIGHLIGHT_MS)
                highlight.rowId = null
            }
        }
    }

    fun closeSheet() {
        inSheet = null
    }
}

/** The words a quote keeps, for an original that is not here. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun QuoteOriginalSheet(originals: QuoteOriginals) {
    val quote = originals.inSheet ?: return
    GoatModalSheet(
        onDismissRequest = originals::closeSheet,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        title = stringResource(R.string.quote_title),
        onClose = originals::closeSheet,
    ) {
        QuoteOriginalContent(quote)
    }
}

@Composable
internal fun QuoteOriginalContent(quote: QuotedMessage) {
    val colors = GoatTheme.colors
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .verticalScroll(rememberScrollState())
            .padding(horizontal = GoatLayout.ScreenHorizontalPadding)
            .padding(bottom = 24.dp)
            .testTag("goat-quote-original"),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        quote.authorLabel?.let { Text(it, style = GoatType.Caption, fontWeight = FontWeight.SemiBold, color = colors.foregroundMuted) }
        GoatSelectionContainer {
            // The quote of an old message is Markdown. Its plain words read better here than the marks.
            Text(quote.selectedText?.takeUnless { quote.isWrittenInText } ?: quote.excerpt, style = GoatType.Body, color = colors.foreground)
        }
        Text(stringResource(R.string.quote_original_away), style = GoatType.Caption, color = colors.foregroundMuted)
    }
}
