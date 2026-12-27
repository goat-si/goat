package si.goat.mobile.features.quotes

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.FormatQuote
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.core.ffi.QuotedMessage
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatType

/** [COMPOSER] fills the message box above the text field. [SENT] is as wide as its words, inside a message bubble. */
enum class GoatQuoteStyle { COMPOSER, SENT }

/** A quote where the message box shows its attachments. Without [onRemove] it stays with the message. */
@Composable
internal fun ComposerQuote(quote: QuotedMessage, onRemove: (() -> Unit)?) = GoatQuoteBlock(
    quote.authorLabel, quote.excerpt, GoatQuoteStyle.COMPOSER, Modifier.padding(start = 14.dp, top = 4.dp), onClose = onRemove,
)

private const val EXCERPT_LINES = 3
private val GlyphSize = 16.dp
private val GlyphGap = 8.dp
private val CloseGlyphSize = 18.dp

/**
 * The quoted message above somebody's own words: a quote mark, who wrote it, and up to three lines of it in muted ink. It has no fill,
 * border or stripe, because it always sits on a surface that has them (DESIGN.md PHIL-01, INV-02, INV-03).
 *
 * It takes plain values and reads no store, so any chat can show it.
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
fun GoatQuoteBlock(
    authorLabel: String?,
    excerpt: String,
    style: GoatQuoteStyle,
    modifier: Modifier = Modifier,
    /** Shows the original. */
    onClick: (() -> Unit)? = null,
    /** What a long press on the message around the block does. */
    onLongClick: (() -> Unit)? = null,
    /** Takes the quote off the message that is being written. */
    onClose: (() -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    val named = authorLabel?.trim().orEmpty()
    // A message saved before quotes had authors names no one.
    val author = named.ifEmpty { stringResource(R.string.quote_title) }
    val spoken = if (named.isEmpty()) stringResource(R.string.quote_spoken, excerpt) else stringResource(R.string.quote_spoken_from, named, excerpt)
    val showLabel = stringResource(R.string.quote_show_original)
    val fills = style == GoatQuoteStyle.COMPOSER
    Row(modifier = if (fills) modifier.fillMaxWidth() else modifier, verticalAlignment = Alignment.Top) {
        Row(
            modifier = Modifier
                .weight(1f, fill = fills)
                .then(
                    if (onClick == null) Modifier
                    else Modifier.combinedClickable(onLongClick = onLongClick, onClick = onClick).heightIn(min = GoatLayout.MinTouchTarget),
                )
                .clearAndSetSemantics {
                    contentDescription = spoken
                    if (onClick != null) {
                        role = Role.Button
                        onClick(label = showLabel) { onClick(); true }
                    }
                }
                .padding(vertical = 4.dp)
                .testTag("goat-quote-block"),
            horizontalArrangement = Arrangement.spacedBy(GlyphGap),
        ) {
            Icon(Icons.Outlined.FormatQuote, contentDescription = null, tint = colors.foregroundMuted, modifier = Modifier.size(GlyphSize))
            Column {
                Text(
                    author, style = GoatType.Caption, fontWeight = FontWeight.SemiBold, color = colors.foregroundMuted,
                    maxLines = 1, overflow = TextOverflow.Ellipsis,
                )
                Text(excerpt, style = GoatType.Caption, color = colors.foregroundMuted, maxLines = EXCERPT_LINES, overflow = TextOverflow.Ellipsis)
            }
        }
        if (onClose != null) {
            val closeLabel = stringResource(R.string.quote_remove)
            Box(
                modifier = Modifier
                    .size(GoatLayout.MinTouchTarget)
                    .clickable(role = Role.Button, onClick = onClose)
                    .semantics { contentDescription = closeLabel }
                    .testTag("goat-quote-close"),
                contentAlignment = Alignment.Center,
            ) {
                Icon(Icons.Rounded.Close, contentDescription = null, tint = colors.foregroundMuted, modifier = Modifier.size(CloseGlyphSize))
            }
        }
    }
}
