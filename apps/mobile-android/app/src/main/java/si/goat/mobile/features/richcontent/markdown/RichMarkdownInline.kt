package si.goat.mobile.features.richcontent.markdown

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.AnnotatedString
import si.goat.mobile.designsystem.theme.GoatMarkTheme
import si.goat.mobile.features.richcontent.marks.InlineMark
import si.goat.mobile.features.richcontent.media.parseMarkdownImageMatches
import si.goat.mobile.navigation.GoatDeepLink

/** Colours inline Markdown uses: link, inline code ink and its background. */
data class InlineMarkdownColors(
    val link: Color,
    val code: Color,
    val codeBackground: Color,
    /** How a mark is drawn. Null reads as plain text. */
    val markLook: (InlineMark) -> GoatMarkTheme.Look? = { null },
)

/** An inline image in a paragraph (`![alt](src "title")`), with its place in the text. */
data class InlineImageMatch(val range: IntRange, val source: String, val alt: String, val title: String?)

internal fun isCjkOrHangulChar(ch: Char): Boolean {
    val code = ch.code
    return code in 0x1100..0x11FF ||
        code in 0x3000..0x318F ||
        code in 0x3400..0x4DBF ||
        code in 0x4E00..0x9FFF ||
        code in 0xAC00..0xD7AF ||
        code in 0xF900..0xFAFF ||
        code in 0xFF00..0xFFEF
}

/** Every inline image of a paragraph, in order. */
fun findInlineImages(text: String): List<InlineImageMatch> =
    parseMarkdownImageMatches(text).map { InlineImageMatch(it.range, it.ref.source, it.ref.alt, it.ref.title) }

/**
 * Inline Markdown to styled text: `**strong**`, `__strong__`, `*em*`, `_em_`, `~~strike~~`, `` `code` ``,
 * `[label](href)`, `<https://…>` and bare https links, and backslash escapes. A link carries a string
 * annotation with tag [LINK_TAG] holding its href; the renderer turns it into a clickable link.
 * When [allowFileLinks] is true (caller verified `navigator.canOpen(GoatRouteName.ThreadFile)` and a
 * conversation thread is in scope), workspace file links become clickable links too. An app link
 * (`goat2://…`) is a link only when [canOpenAppLink] says the app can open it (the navigator's
 * [canOpenLink]); without a check it stays plain text.
 */
fun inlineMarkdown(
    text: String,
    colors: InlineMarkdownColors,
    allowFileLinks: Boolean = false,
    canOpenAppLink: (GoatDeepLink) -> Boolean = { false },
    canOpenThreadLink: (threadId: String) -> Boolean = { false },
    mathEnabled: Boolean = false,
): AnnotatedString =
    RustRichMarkdownBridge.parseInlineToAnnotatedString(
        text = text,
        colors = colors,
        allowFileLinks = allowFileLinks,
        canOpenAppLink = canOpenAppLink,
        canOpenThreadLink = canOpenThreadLink,
        mathEnabled = mathEnabled,
    )

const val LINK_TAG = "rich-link"

/** Annotation over an inline thread chip (`goat-thread://v1/...`) for monochrome pill rendering. */
const val THREAD_CHIP_TAG = "rich-thread-chip"
const val THREAD_CHIP_ID_PREFIX = "rich-thread-chip:"

/** Annotation over an inline formula's placeholder; its item is the TeX ([MarkdownText] sizes and draws it). */
const val INLINE_MATH_TAG = "rich-inline-math"

/**
 * Whether a Markdown link opens something here: a web page, an app link whose route [canOpenAppLink]
 * confirms, a thread link (`goat-thread://v1/<id>`) [canOpenThreadLink] confirms, or — only when
 * [allowFileLinks] is true — a workspace file link that opens `GoatRoute.ThreadFile`.
 */
fun isOpenableMarkdownHref(
    href: String,
    allowFileLinks: Boolean = false,
    canOpenAppLink: (GoatDeepLink) -> Boolean = { false },
    canOpenThreadLink: (String) -> Boolean = { false },
): Boolean =
    ((href.startsWith("http://", ignoreCase = true) || href.startsWith("https://", ignoreCase = true)) && !isWebLinkNeverFromAMessage(href)) ||
        parseThreadLinkHref(href)?.let(canOpenThreadLink) == true ||
        messageAppLink(href)?.let(canOpenAppLink) == true ||
        (allowFileLinks && parseMarkdownFileLink(href)?.let { resolveFileLinkPath(it.path) } != null)
