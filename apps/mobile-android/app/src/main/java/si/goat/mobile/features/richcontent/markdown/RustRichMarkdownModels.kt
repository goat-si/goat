package si.goat.mobile.features.richcontent.markdown

import androidx.compose.runtime.Immutable

/** Options mirror of Rust `FfiRichMarkdownOptions` (`LANE-RS-7`). */
internal data class RustRichMarkdownOptions(
    val maskFrontmatter: Boolean = true,
    val enableDetails: Boolean = true,
    val enableMath: Boolean = true,
    val enableGithubAlerts: Boolean = true,
)

/** Span mirror of Rust `FfiMarkdownSpan` (half-open UTF-8 bytes & UTF-16 code units). */
internal data class RustMarkdownSpan(
    val byteStart: Long = 0L,
    val byteEnd: Long = 0L,
    val utf16Start: Long = 0L,
    val utf16End: Long = 0L,
)

enum class RustRichMarkdownRunKind {
    TEXT,
    CODE,
    SOFT_BREAK,
    HARD_BREAK,
    IMAGE,
    INLINE_MATH,
    DISPLAY_MATH,
}

enum class RustMarkdownLinkKind {
    INLINE,
    AUTOLINK,
    IMAGE,
}

data class RustRichMarkdownInlineRun(
    val kind: RustRichMarkdownRunKind,
    val styleMask: Int = 0,
    val linkIndex: Int? = null,
    val imageIndex: Int? = null,
    val mathIndex: Int? = null,
    val displayUtf16Start: Int = 0,
    val displayUtf16End: Int = 0,
)

data class RustMarkdownLink(
    val kind: RustMarkdownLinkKind,
    val href: String,
    val title: String? = null,
    val blockedReason: String? = null,
) {
    val isBlocked: Boolean get() = blockedReason != null
}

data class RustRichMarkdownMathRange(
    val displayMode: Boolean,
    val tex: String,
)

/** Inline text as the document parse read it: escapes resolved, links and styles in [runs]. */
@Immutable
data class RustRichMarkdownText(
    val text: String,
    val runs: List<RustRichMarkdownInlineRun> = emptyList(),
    val links: List<RustMarkdownLink> = emptyList(),
    val mathRanges: List<RustRichMarkdownMathRange> = emptyList(),
)

internal data class RustRichMarkdownTableCell(
    val text: RustRichMarkdownText,
    val span: RustMarkdownSpan = RustMarkdownSpan(),
)

internal sealed interface RustRichMarkdownNodeKind {
    data class Paragraph(val text: RustRichMarkdownText) : RustRichMarkdownNodeKind
    data class Heading(val level: Int, val setext: Boolean, val text: RustRichMarkdownText) : RustRichMarkdownNodeKind
    data class CodeBlock(
        val fenced: Boolean,
        val fenceClosed: Boolean,
        val info: String,
        val language: String?,
        val code: String,
    ) : RustRichMarkdownNodeKind
    data class BlockQuote(val alert: String? = null) : RustRichMarkdownNodeKind
    data class ListBlock(
        val ordered: Boolean,
        val start: Int,
        val tight: Boolean,
        val marker: String,
    ) : RustRichMarkdownNodeKind
    data class ListItem(val checked: Boolean? = null) : RustRichMarkdownNodeKind
    data class Table(
        val alignments: List<TableColumnAlignment>,
        val header: List<RustRichMarkdownTableCell>,
        val rows: List<List<RustRichMarkdownTableCell>>,
    ) : RustRichMarkdownNodeKind
    data object ThematicBreak : RustRichMarkdownNodeKind
    data class MathBlock(val tex: String, val raw: String, val closed: Boolean) : RustRichMarkdownNodeKind
    data class Details(
        val summary: String?,
        val summaryText: RustRichMarkdownText?,
        val open: Boolean,
        val closed: Boolean,
    ) : RustRichMarkdownNodeKind
}

internal data class RustRichMarkdownBlockNode(
    val parent: Int?,
    val depth: Int,
    val span: RustMarkdownSpan,
    val kind: RustRichMarkdownNodeKind,
)

internal data class RustRichMarkdownBlock(
    val id: Long,
    val span: RustMarkdownSpan,
    val nodes: List<RustRichMarkdownBlockNode>,
)

internal data class RustRichMarkdownDocument(
    val blocks: List<RustRichMarkdownBlock>,
)

/** An image as written. [source] is not checked for safety. */
internal data class RustMarkdownImage(val source: String, val alt: String, val title: String?, val span: RustMarkdownSpan)

/** A stretch of text, or one top-level fold. */
internal data class RustMarkdownDetailsPart(val span: RustMarkdownSpan, val fold: RustMarkdownDetailsFold?)

internal data class RustMarkdownDetailsFold(val summary: String?, val open: Boolean, val body: RustMarkdownSpan)

/** Abstraction over Rust `StreamingMarkdownSession` (`LANE-RS-7`) for streaming assistant feeds. */
internal interface RustStreamingMarkdownSession {
    fun appendDelta(chunk: String)
    fun reset(fullText: String)
    fun richSnapshot(options: RustRichMarkdownOptions = RustRichMarkdownOptions()): RustRichMarkdownDocument
    fun close()
}
