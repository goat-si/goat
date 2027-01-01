package si.goat.mobile.features.bots.chat

import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.core.ffi.QuotedMessage
import si.goat.mobile.designsystem.l10n.describedAs
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.bots.LocalBotLinks
import si.goat.mobile.features.quotes.GoatQuoteBlock
import si.goat.mobile.features.quotes.GoatQuoteStyle
import si.goat.mobile.features.richcontent.selection.LocalMessageQuote
import si.goat.mobile.features.richcontent.selection.MessageSelectionContainer

private val BUBBLE_HORIZONTAL = 14.dp
private val BUBBLE_VERTICAL = 9.dp

/**
 * The words of the person's bubble. A tap on a link opens it and a long press anywhere selects words, also those of a link: the tap is
 * read here, and it does not come after a long press.
 */
@Composable
internal fun GoatBotUserBubbleText(
    text: String,
    plainText: String,
    modifier: Modifier,
    menuActions: List<CustomAccessibilityAction>,
    onQuote: ((String) -> Unit)?,
) {
    val colors = GoatTheme.colors
    val opener = LocalBotLinks.current
    val words = remember(text) { GoatBotUserText.linked(text) }
    val links = remember(words, opener) { words.links.filter { opener?.canOpen(it.href) == true } }
    val annotated = remember(words, links, colors.link) {
        AnnotatedString.Builder(words.text).apply {
            links.forEach { addStyle(SpanStyle(color = colors.link, textDecoration = TextDecoration.Underline), it.start, it.end) }
        }.toAnnotatedString()
    }
    var layout by remember { mutableStateOf<TextLayoutResult?>(null) }
    val linkActions = links.map { link ->
        CustomAccessibilityAction(stringResource(R.string.b25_open_named, link.title)) {
            opener?.open(link.href)
            true
        }
    }
    val touch = if (links.isEmpty()) Modifier else Modifier.pointerInput(words, links, opener) {
        detectTapGestures(
            onTap = { at ->
                val inText = Offset(at.x - BUBBLE_HORIZONTAL.toPx(), at.y - BUBBLE_VERTICAL.toPx())
                layout?.offsetAt(inText)?.let { offset -> links.firstOrNull { offset in it.start until it.end } }?.let { opener?.open(it.href) }
            },
        )
    }
    CompositionLocalProvider(LocalMessageQuote provides onQuote) {
        MessageSelectionContainer(modifier) {
            Text(
                text = annotated,
                style = MaterialTheme.typography.bodyLarge,
                color = colors.foreground,
                onTextLayout = { layout = it },
                modifier = touch.padding(horizontal = BUBBLE_HORIZONTAL, vertical = BUBBLE_VERTICAL).describedAs(stringResource(R.string.label_you_said, plainText))
                    .semantics {
                    customActions = linkActions + menuActions
                },
            )
        }
    }
}

/** The bubble of the person's message. A quote sits above the words in the same bubble, and without one the words are the bubble. */
@Composable
internal fun GoatBotQuotedBubble(
    quote: QuotedMessage?,
    bubble: Modifier,
    onOpenQuote: ((QuotedMessage) -> Unit)?,
    words: @Composable (Modifier) -> Unit,
) {
    if (quote == null) return words(bubble)
    Column(bubble) {
        GoatQuoteBlock(
            quote.authorLabel, quote.excerpt, GoatQuoteStyle.SENT,
            Modifier.padding(start = BUBBLE_HORIZONTAL, end = BUBBLE_HORIZONTAL, top = BUBBLE_VERTICAL),
            onClick = onOpenQuote?.let { open -> { open(quote) } },
        )
        words(Modifier)
    }
}

/** The character under [at], or null beside the text. */
private fun TextLayoutResult.offsetAt(at: Offset): Int? {
    if (at.y < 0f || at.y > size.height) return null
    val line = getLineForVerticalPosition(at.y)
    if (at.x < getLineLeft(line) || at.x > getLineRight(line)) return null
    return getOffsetForPosition(at).coerceAtMost((layoutInput.text.length - 1).coerceAtLeast(0))
}
