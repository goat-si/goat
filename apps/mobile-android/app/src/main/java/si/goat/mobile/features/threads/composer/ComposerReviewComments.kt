package si.goat.mobile.features.threads.composer

import si.goat.mobile.features.prs.review.ReviewCommentFormat

/** A review comment carried by a message. [raw] is what the agent reads, the rest what a person does. */
internal data class ComposerReviewComment(val raw: String, val path: String, val range: String, val text: String) {
    val fileName: String get() = path.substringAfterLast('/')

    /** "LiveThing.kt +12 to +14". A comment on a whole file has no range. */
    val title: String get() = if (range == "file" || range == "review" || range == "line") fileName else "$fileName $range"
}

/** Text without its `<review_comment>` blocks, and the blocks. */
internal data class ComposerReviewSplit(val body: String, val comments: List<ComposerReviewComment>)

/**
 * The diff viewer adds comments to a message as XML blocks. They stay in the draft, because the computer and the diff viewer
 * read them there, and no person ever has to look at them.
 */
internal object ComposerReviewComments {
    private const val OPENING = "<review_comment"
    private const val GAP = "\n\n"
    private val BLOCK = Regex("""<review_comment\b[^>]*>[\s\S]*?</review_comment>""")

    fun split(text: String): ComposerReviewSplit {
        if (OPENING !in text) return ComposerReviewSplit(text, emptyList())
        val code = ComposerInlineTokens.codeRanges(text)
        val comments = ArrayList<ComposerReviewComment>()
        val body = StringBuilder(text.length)
        var cursor = 0
        for (match in BLOCK.findAll(text)) {
            val start = match.range.first
            val end = match.range.last + 1
            if (code.any { (from, to) -> from <= start && end <= to }) continue
            val parsed = ReviewCommentFormat.parse(match.value) ?: continue
            comments += ComposerReviewComment(match.value, parsed.filePath, parsed.rangeLabel, parsed.comment.trim())
            val before = text.substring(cursor, start)
            body.append(if (before.endsWith(GAP)) before.dropLast(GAP.length) else before)
            cursor = end
        }
        if (comments.isEmpty()) return ComposerReviewSplit(text, emptyList())
        val rest = text.substring(cursor)
        body.append(if (body.isEmpty()) rest.removePrefix(GAP) else rest)
        return ComposerReviewSplit(body.toString(), comments)
    }

    fun join(body: String, comments: List<ComposerReviewComment>): String =
        (listOf(body).filter { it.isNotEmpty() } + comments.map { it.raw }).joinToString(GAP)

    /** One comment as plain words, for a copy, a search or a one-line preview. */
    fun plain(text: String): String {
        val split = split(text)
        if (split.comments.isEmpty()) return text
        return (listOf(split.body.trim()) + split.comments.map { "${it.title}: ${it.text}" }).filter { it.isNotEmpty() }.joinToString(GAP)
    }
}
