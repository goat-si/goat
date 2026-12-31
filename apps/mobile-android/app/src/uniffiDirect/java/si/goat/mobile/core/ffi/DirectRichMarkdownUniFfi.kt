package si.goat.mobile.core.ffi

import expo.modules.goatpenrs.core.FfiMarkdownAlignment
import expo.modules.goatpenrs.core.FfiMarkdownBlockedReason
import expo.modules.goatpenrs.core.FfiMarkdownLink
import expo.modules.goatpenrs.core.FfiMarkdownLinkKind
import expo.modules.goatpenrs.core.FfiMarkdownLinkTarget
import expo.modules.goatpenrs.core.FfiMarkdownSpan
import expo.modules.goatpenrs.core.FfiRichMarkdownBlock
import expo.modules.goatpenrs.core.FfiRichMarkdownBlockNode
import expo.modules.goatpenrs.core.FfiRichMarkdownDocument
import expo.modules.goatpenrs.core.FfiRichMarkdownInlineRun
import expo.modules.goatpenrs.core.FfiRichMarkdownMathRange
import expo.modules.goatpenrs.core.FfiRichMarkdownNodeKind
import expo.modules.goatpenrs.core.FfiRichMarkdownOptions
import expo.modules.goatpenrs.core.FfiRichMarkdownRunKind
import expo.modules.goatpenrs.core.FfiRichMarkdownTableCell
import expo.modules.goatpenrs.core.FfiRichMarkdownText
import expo.modules.goatpenrs.core.StreamingMarkdownSession
import expo.modules.goatpenrs.core.ffiClassifyMarkdownLink
import expo.modules.goatpenrs.core.findMarkdownImages
import expo.modules.goatpenrs.core.parseMarkdownInline
import expo.modules.goatpenrs.core.parseRichMarkdownWithOptions
import expo.modules.goatpenrs.core.splitMarkdownDetails
import si.goat.mobile.features.richcontent.markdown.RustMarkdownDetailsFold
import si.goat.mobile.features.richcontent.markdown.RustMarkdownDetailsPart
import si.goat.mobile.features.richcontent.markdown.RustMarkdownImage
import si.goat.mobile.features.richcontent.markdown.RustMarkdownLink
import si.goat.mobile.features.richcontent.markdown.RustMarkdownLinkKind
import si.goat.mobile.features.richcontent.markdown.RustMarkdownSpan
import si.goat.mobile.features.richcontent.markdown.RustRichMarkdownBlock
import si.goat.mobile.features.richcontent.markdown.RustRichMarkdownBlockNode
import si.goat.mobile.features.richcontent.markdown.RustRichMarkdownDocument
import si.goat.mobile.features.richcontent.markdown.RustRichMarkdownInlineRun
import si.goat.mobile.features.richcontent.markdown.RustRichMarkdownMathRange
import si.goat.mobile.features.richcontent.markdown.RustRichMarkdownNodeKind
import si.goat.mobile.features.richcontent.markdown.RustRichMarkdownOptions
import si.goat.mobile.features.richcontent.markdown.RustRichMarkdownRunKind
import si.goat.mobile.features.richcontent.markdown.RustRichMarkdownTableCell
import si.goat.mobile.features.richcontent.markdown.RustRichMarkdownText
import si.goat.mobile.features.richcontent.markdown.RustStreamingMarkdownSession
import si.goat.mobile.features.richcontent.markdown.TableColumnAlignment

/**
 * Direct compile-time UniFFI adapter (zero reflection, 100% R8-safe) for `markdown_ffi`
 * (`parse_rich_markdown_with_options` and `StreamingMarkdownSession`).
 */
internal object DirectRichMarkdownUniFfi {
    const val IS_DIRECT_COMPILED: Boolean = true

    /** Whether the library loads and has the Markdown exports. */
    val isAvailable: Boolean by lazy { findImagesOrNull("") != null }

    fun parseRichMarkdownOrNull(
        markdown: String,
        options: RustRichMarkdownOptions = RustRichMarkdownOptions(),
    ): RustRichMarkdownDocument? =
        try {
            val ffiDoc = parseRichMarkdownWithOptions(markdown, options.toFfi())
            mapDocument(ffiDoc)
        } catch (_: LinkageError) {
            null
        } catch (_: Throwable) {
            null
        }

    fun parseInlineOrNull(text: String, mathEnabled: Boolean): RustRichMarkdownText? =
        orNull { mapRichText(parseMarkdownInline(text, mathEnabled)) }

    fun findImagesOrNull(text: String): List<RustMarkdownImage>? = orNull {
        findMarkdownImages(text).map { RustMarkdownImage(it.source, it.alt, it.title, mapSpan(it.span)) }
    }

    fun splitDetailsOrNull(text: String): List<RustMarkdownDetailsPart>? = orNull {
        splitMarkdownDetails(text).map { part ->
            RustMarkdownDetailsPart(mapSpan(part.span), part.fold?.let { RustMarkdownDetailsFold(it.summary, it.open, mapSpan(it.body)) })
        }
    }

    /** True for `javascript:`, `file:`, `data:` and hidden characters, also when they are encoded. */
    fun isDangerousAddress(address: String): Boolean {
        val target = orNull { ffiClassifyMarkdownLink(address) } ?: return true
        return (target as? FfiMarkdownLinkTarget.Blocked)?.reason == FfiMarkdownBlockedReason.DANGEROUS_SCHEME
    }

    private inline fun <T> orNull(read: () -> T): T? = try {
        read()
    } catch (_: Throwable) {
        null
    }

    fun openStreamingSessionOrNull(): RustStreamingMarkdownSession? =
        try {
            DirectStreamingMarkdownSession(StreamingMarkdownSession())
        } catch (_: LinkageError) {
            null
        } catch (_: Throwable) {
            null
        }

    private fun RustRichMarkdownOptions.toFfi(): FfiRichMarkdownOptions = FfiRichMarkdownOptions(
        maskFrontmatter = maskFrontmatter,
        enableDetails = enableDetails,
        enableMath = enableMath,
        enableGithubAlerts = enableGithubAlerts,
    )

    private fun mapDocument(raw: FfiRichMarkdownDocument): RustRichMarkdownDocument =
        RustRichMarkdownDocument(blocks = raw.blocks.map(::mapBlock))

    private fun mapBlock(raw: FfiRichMarkdownBlock): RustRichMarkdownBlock = RustRichMarkdownBlock(
        id = raw.id.toLong(),
        span = mapSpan(raw.span),
        nodes = raw.nodes.map(::mapNode),
    )

    private fun mapNode(raw: FfiRichMarkdownBlockNode): RustRichMarkdownBlockNode = RustRichMarkdownBlockNode(
        parent = raw.parent?.toInt(),
        depth = raw.depth.toInt(),
        span = mapSpan(raw.span),
        kind = mapNodeKind(raw.kind),
    )

    private fun mapNodeKind(raw: FfiRichMarkdownNodeKind): RustRichMarkdownNodeKind = when (raw) {
        is FfiRichMarkdownNodeKind.Paragraph -> RustRichMarkdownNodeKind.Paragraph(mapRichText(raw.text))
        is FfiRichMarkdownNodeKind.Heading -> RustRichMarkdownNodeKind.Heading(
            level = raw.level.toInt() and 0xFF,
            setext = raw.setext,
            text = mapRichText(raw.text),
        )
        is FfiRichMarkdownNodeKind.CodeBlock -> RustRichMarkdownNodeKind.CodeBlock(
            fenced = raw.fenced,
            fenceClosed = raw.fenceClosed,
            info = raw.info,
            language = raw.language,
            code = raw.code,
        )
        is FfiRichMarkdownNodeKind.BlockQuote -> RustRichMarkdownNodeKind.BlockQuote(raw.alert?.name)
        is FfiRichMarkdownNodeKind.ListBlock -> RustRichMarkdownNodeKind.ListBlock(
            ordered = raw.ordered,
            start = raw.start.toInt(),
            tight = raw.tight,
            marker = raw.marker,
        )
        is FfiRichMarkdownNodeKind.ListItem -> RustRichMarkdownNodeKind.ListItem(
            checked = raw.task?.checked,
        )
        is FfiRichMarkdownNodeKind.Table -> RustRichMarkdownNodeKind.Table(
            alignments = raw.alignments.map { align ->
                when (align) {
                    FfiMarkdownAlignment.CENTER -> TableColumnAlignment.CENTER
                    FfiMarkdownAlignment.RIGHT -> TableColumnAlignment.END
                    FfiMarkdownAlignment.LEFT, FfiMarkdownAlignment.NONE -> TableColumnAlignment.START
                }
            },
            header = raw.header.map(::mapTableCell),
            rows = raw.rows.map { row -> row.cells.map(::mapTableCell) },
        )
        FfiRichMarkdownNodeKind.ThematicBreak -> RustRichMarkdownNodeKind.ThematicBreak
        is FfiRichMarkdownNodeKind.MathBlock -> RustRichMarkdownNodeKind.MathBlock(
            tex = raw.tex,
            raw = raw.raw,
            closed = raw.closed,
        )
        is FfiRichMarkdownNodeKind.Details -> RustRichMarkdownNodeKind.Details(
            summary = raw.summary,
            summaryText = raw.summaryText?.let(::mapRichText),
            open = raw.open,
            closed = raw.closed,
        )
    }

    private fun mapTableCell(raw: FfiRichMarkdownTableCell): RustRichMarkdownTableCell =
        RustRichMarkdownTableCell(text = mapRichText(raw.text), span = mapSpan(raw.span))

    private fun mapRichText(raw: FfiRichMarkdownText): RustRichMarkdownText = RustRichMarkdownText(
        text = raw.text,
        runs = raw.runs.map(::mapRun),
        links = raw.links.map(::mapLink),
        mathRanges = raw.mathRanges.map(::mapMathRange),
    )

    private fun mapRun(raw: FfiRichMarkdownInlineRun): RustRichMarkdownInlineRun {
        val kind = when (raw.kind) {
            FfiRichMarkdownRunKind.TEXT -> RustRichMarkdownRunKind.TEXT
            FfiRichMarkdownRunKind.CODE -> RustRichMarkdownRunKind.CODE
            FfiRichMarkdownRunKind.SOFT_BREAK -> RustRichMarkdownRunKind.SOFT_BREAK
            FfiRichMarkdownRunKind.HARD_BREAK -> RustRichMarkdownRunKind.HARD_BREAK
            FfiRichMarkdownRunKind.IMAGE -> RustRichMarkdownRunKind.IMAGE
            FfiRichMarkdownRunKind.INLINE_MATH -> RustRichMarkdownRunKind.INLINE_MATH
            FfiRichMarkdownRunKind.DISPLAY_MATH -> RustRichMarkdownRunKind.DISPLAY_MATH
        }
        return RustRichMarkdownInlineRun(
            kind = kind,
            styleMask = raw.style.toInt() and 0xFF,
            linkIndex = raw.linkIndex?.toInt(),
            imageIndex = raw.imageIndex?.toInt(),
            mathIndex = raw.mathIndex?.toInt(),
            displayUtf16Start = raw.display.utf16Start.toInt(),
            displayUtf16End = raw.display.utf16End.toInt(),
        )
    }

    private fun mapLink(raw: FfiMarkdownLink): RustMarkdownLink {
        val kind = when (raw.kind) {
            FfiMarkdownLinkKind.INLINE -> RustMarkdownLinkKind.INLINE
            FfiMarkdownLinkKind.AUTOLINK -> RustMarkdownLinkKind.AUTOLINK
            FfiMarkdownLinkKind.IMAGE -> RustMarkdownLinkKind.IMAGE
        }
        val blockedReason = (raw.target as? FfiMarkdownLinkTarget.Blocked)?.reason?.name
        return RustMarkdownLink(
            kind = kind,
            href = raw.href,
            title = raw.title,
            blockedReason = blockedReason,
        )
    }

    private fun mapMathRange(raw: FfiRichMarkdownMathRange): RustRichMarkdownMathRange =
        RustRichMarkdownMathRange(displayMode = raw.displayMode, tex = raw.tex)

    private fun mapSpan(raw: FfiMarkdownSpan): RustMarkdownSpan = RustMarkdownSpan(
        byteStart = raw.byteStart.toLong(),
        byteEnd = raw.byteEnd.toLong(),
        utf16Start = raw.utf16Start.toLong(),
        utf16End = raw.utf16End.toLong(),
    )

    private class DirectStreamingMarkdownSession(
        private val handle: StreamingMarkdownSession,
    ) : RustStreamingMarkdownSession {
        private var revision: Long = 0L

        override fun appendDelta(chunk: String) {
            if (chunk.isEmpty()) return
            val delta = handle.appendDelta(revision.coerceAtLeast(0L).toULong(), chunk)
            revision = delta.revision.toLong()
        }

        override fun reset(fullText: String) {
            val snap = handle.reset(fullText)
            revision = snap.revision.toLong()
        }

        override fun richSnapshot(options: RustRichMarkdownOptions): RustRichMarkdownDocument =
            mapDocument(handle.richSnapshot(options.toFfi()))

        override fun close() {
            runCatching { handle.close() }
        }
    }
}
