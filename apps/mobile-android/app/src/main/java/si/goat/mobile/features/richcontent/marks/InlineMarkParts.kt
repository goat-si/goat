package si.goat.mobile.features.richcontent.marks

import si.goat.mobile.features.richcontent.markdown.RustRichMarkdownInlineRun
import si.goat.mobile.features.richcontent.markdown.RustRichMarkdownRunKind
import si.goat.mobile.features.richcontent.markdown.RustRichMarkdownText
import si.goat.mobile.features.richcontent.markdown.splitInlineAtMedia
import si.goat.mobile.features.richcontent.media.MarkdownParagraphSegment
import si.goat.mobile.features.richcontent.media.splitMarkdownParagraphMedia

private const val MAX_DEPTH = 8

/** One part of a paragraph that is drawn on its own. [inline] is the parsed text of a text segment. */
internal data class ParagraphPart(val segment: MarkdownParagraphSegment, val inline: RustRichMarkdownText? = null)

/**
 * The texts and media of a paragraph in reading order (iOS InlineMarkParts.swift). A mark that goes on behind an image is closed
 * before it and opened again after it, so every text has whole marks. Texts that held nothing but its syntax are gone.
 */
internal fun paragraphParts(source: String, inline: RustRichMarkdownText?): List<ParagraphPart> {
    val segments = splitMarkdownParagraphMedia(source)
    val texts = segments.filterIsInstance<MarkdownParagraphSegment.Text>().map { it.text }
    if (segments.size < 2 || texts.none(InlineMarkScanner::mayContain)) {
        val parsed = if (segments.size > 1) inline?.let { splitInlineAtMedia(it, segments) } else null
        return segments.mapIndexed { index, segment -> ParagraphPart(segment, parsed?.get(index)) }
    }
    val parsed = inline?.let { splitInlineAtMedia(it.repairedForMarks(), segments) }?.filterNotNull()
    val wraps = markWraps(texts, isSource = true)
    val parsedWraps = parsed?.let { parts -> markWraps(parts.map { it.maskedForMarks() }, isSource = false) }
    var next = 0
    return segments.mapNotNull { segment ->
        if (segment !is MarkdownParagraphSegment.Text) return@mapNotNull ParagraphPart(segment)
        val index = next++
        // Every image would repeat every open mark.
        val text = if (wraps == null) InlineMarkScanner.strip(segment.text, excerpt = true) else wraps[index].around(segment.text)
        if (InlineMarkScanner.strip(text).isBlank()) return@mapNotNull null
        ParagraphPart(MarkdownParagraphSegment.Text(text), if (parsedWraps == null) null else parsed[index].wrapped(parsedWraps[index]))
    }
}

/** What closes and opens the marks around one text again. */
private data class MarkWrap(val before: String, val after: String) {
    fun around(text: String) = before + text + after
}

/** Null when marks are nested too deep. */
private fun markWraps(texts: List<String>, isSource: Boolean): List<MarkWrap>? {
    val joined = texts.joinToString(InlineMarkScanner.BLANK.toString())
    val scan = InlineMarkScan(joined, isSource = isSource)
    scan.readBlock(0, joined.length)
    var end = -1
    val open = scan.openMarks(texts.map { text -> (end + text.length + 1).also { end = it } })
    if (open.any { it.size > MAX_DEPTH }) return null
    return texts.indices.map { index ->
        MarkWrap(
            before = InlineMarkScanner.OPENER.repeat(if (index > 0) open[index - 1].size else 0),
            after = open[index].asReversed().joinToString("") { "]{rank=${it.rank} tone=${it.tone.wireName}}" },
        )
    }
}

private fun RustRichMarkdownText.textOf(run: RustRichMarkdownInlineRun): String {
    val start = run.displayUtf16Start.coerceIn(0, text.length)
    return text.substring(start, run.displayUtf16End.coerceIn(start, text.length))
}

/** The text of the runs. Code, formulas and links are blank: marks do not read them. */
private fun RustRichMarkdownText.maskedForMarks(): String = runs.joinToString("") { run ->
    val value = textOf(run)
    val isAtom = run.linkIndex != null || (run.kind != RustRichMarkdownRunKind.TEXT && value.isNotBlank())
    if (isAtom) InlineMarkScanner.BLANK.toString().repeat(value.length) else value
}

private fun RustRichMarkdownText.wrapped(wrap: MarkWrap): RustRichMarkdownText {
    val text = StringBuilder(wrap.before)
    val shown = ArrayList<RustRichMarkdownInlineRun>(runs.size + 2)
    if (wrap.before.isNotEmpty()) shown += RustRichMarkdownInlineRun(RustRichMarkdownRunKind.TEXT, displayUtf16End = text.length)
    for (run in runs) {
        val start = text.length
        text.append(textOf(run))
        shown += run.copy(displayUtf16Start = start, displayUtf16End = text.length)
    }
    val end = text.length
    text.append(wrap.after)
    if (wrap.after.isNotEmpty()) shown += RustRichMarkdownInlineRun(RustRichMarkdownRunKind.TEXT, displayUtf16Start = end, displayUtf16End = text.length)
    return copy(text = text.toString(), runs = shown)
}
