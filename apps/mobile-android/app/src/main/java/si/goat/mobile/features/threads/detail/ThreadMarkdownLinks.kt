package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.InlineTextContent
import androidx.compose.foundation.text.appendInlineContent
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.ContentCopy
import androidx.compose.material.icons.outlined.Forum
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.State
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.LinkInteractionListener
import androidx.compose.ui.text.Placeholder
import androidx.compose.ui.text.PlaceholderVerticalAlign
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLinkStyles
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withLink
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.em
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.designsystem.theme.GoatColorTokens
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import kotlin.math.min


// Hoisted compiled inline Markdown regexes (P0-3: never recompiled during recomposition).
// Negative lookahead prevents adjacent bare URLs (e.g. `https://a.com(https://b.com)`) from merging.
internal val BARE_URL_OR_THREAD_REGEX =
    Regex("""(?:https?://|goat-thread://v1/|t3-thread://v1/)(?:(?!https?://|goat-thread://v1/|t3-thread://v1/)[^\s<>'"`])+""")
internal val THREAD_LINK_HREF_REGEX = Regex("""^(?:goat-thread|t3-thread)://v1/([A-Za-z0-9._:@%-]+)$""")
internal val SAFE_EXTERNAL_URL_REGEX = Regex("""^(?:https?://[^\s<>'"`]+|mailto:[^\s<>'"`]+)$""", RegexOption.IGNORE_CASE)
internal val ALWAYS_STRIP_TRAILING_URL_PUNCT = setOf('.', ',', ';', ':', '!', '?')

internal fun trimTrailingUnbalancedUrlPunctuation(rawUrl: String): Pair<String, String> {
    var openParens = 0
    var closeParens = 0
    var openBrackets = 0
    var closeBrackets = 0
    for (idx in 0 until rawUrl.length) {
        when (rawUrl[idx]) {
            '(' -> openParens++
            ')' -> closeParens++
            '[' -> openBrackets++
            ']' -> closeBrackets++
        }
    }

    var end = rawUrl.length
    while (end > 0) {
        val last = rawUrl[end - 1]
        when {
            last in ALWAYS_STRIP_TRAILING_URL_PUNCT -> end--
            last == ')' && closeParens > openParens -> {
                closeParens--
                end--
            }
            last == '(' && openParens > closeParens -> {
                openParens--
                end--
            }
            last == ']' && closeBrackets > openBrackets -> {
                closeBrackets--
                end--
            }
            last == '[' && openBrackets > closeBrackets -> {
                openBrackets--
                end--
            }
            else -> break
        }
    }
    return rawUrl.substring(0, end) to rawUrl.substring(end)
}

internal fun parseThreadRefId(href: String): String? =
    THREAD_LINK_HREF_REGEX.matchEntire(href)?.groupValues?.getOrNull(1)

/**
 * Pure single-pass linear inline Markdown tokenizer supporting inline code (highest precedence),
 * Markdown links (with balanced destination parens and nested inline spans in labels),
 * angle-bracket autolinks (`<https://...>`), bare HTTP/HTTPS URLs (with O(n) unbalanced trailing
 * punctuation stripping), `goat-thread://` / `t3-thread://` references, and nested `**bold**`,
 * `*italic*`, and `~~strikethrough~~` (single-tilde disabled per DESIGN.md §9).
 */
internal data class ParsedMarkdownLink(
    val label: String,
    val destination: String,
    val nextIndex: Int,
)

internal fun indexOfCharBefore(raw: String, target: Char, start: Int, endExclusive: Int): Int {
    for (idx in start until endExclusive) {
        if (raw[idx] == target) return idx
    }
    return -1
}

internal fun tryParseMarkdownLink(
    raw: String,
    openBracket: Int,
    closeBracket: Int,
    lineEnd: Int,
): ParsedMarkdownLink? {
    if (closeBracket <= openBracket + 1 || closeBracket + 1 >= lineEnd || raw[closeBracket + 1] != '(') {
        return null
    }
    val label = raw.substring(openBracket + 1, closeBracket)

    var pos = closeBracket + 2
    if (pos >= lineEnd) return null

    // Angle-bracket destination: [label](<url>)
    if (raw[pos] == '<') {
        val closeAngle = indexOfCharBefore(raw, '>', start = pos + 1, endExclusive = lineEnd)
        if (closeAngle <= pos + 1 || closeAngle + 1 >= lineEnd || raw[closeAngle + 1] != ')') return null
        val dest = raw.substring(pos + 1, closeAngle).trim()
        if (dest.isEmpty() || dest.any { it.isWhitespace() }) return null
        return ParsedMarkdownLink(label = label, destination = dest, nextIndex = closeAngle + 2)
    }

    // Standard destination supporting balanced nested parentheses like Wikipedia links.
    val destStart = pos
    var parenDepth = 0
    while (pos < lineEnd) {
        val c = raw[pos]
        if (c.isWhitespace()) return null
        when (c) {
            '(' -> parenDepth++
            ')' -> {
                if (parenDepth == 0) {
                    val dest = raw.substring(destStart, pos)
                    if (dest.isEmpty()) return null
                    return ParsedMarkdownLink(label = label, destination = dest, nextIndex = pos + 1)
                }
                parenDepth--
            }
        }
        pos++
    }
    return null
}

/**
 * Finds the closing 2-character delimiter on the same line while skipping over matched inline
 * code spans (so `` **run `x**2` here** `` respects code-span precedence).
 */
