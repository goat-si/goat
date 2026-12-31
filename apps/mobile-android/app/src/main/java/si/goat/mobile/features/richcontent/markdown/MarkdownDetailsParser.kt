package si.goat.mobile.features.richcontent.markdown

import si.goat.mobile.core.ffi.DirectRichMarkdownUniFfi

/**
 * Segment produced by splitting top-level `<details>` folds out of Markdown.
 * Ported from RN `apps/mobile/src/lib/markdownDetails.ts`.
 */
sealed interface MarkdownDetailsSegment {
    val sourceOffset: Int

    data class Markdown(val markdown: String, override val sourceOffset: Int) : MarkdownDetailsSegment

    data class Details(
        val summary: String,
        val body: String,
        val open: Boolean,
        override val sourceOffset: Int,
        /** Where [body] starts in the markdown that was split (after the opening tag and the summary block). */
        val bodyOffset: Int = sourceOffset,
    ) : MarkdownDetailsSegment
}

private val HTML_ENTITY = Regex("""&(?:#(\d+)|#x([0-9a-f]+)|amp|apos|gt|lt|nbsp|quot);""", RegexOption.IGNORE_CASE)

/**
 * Nested folds split at most this deep; deeper text is read as plain Markdown. Shared by the block parser and the
 * GenUI budget plan so both see the same folds.
 */
internal const val MAX_DETAILS_NESTING_DEPTH = 16

/** CommonMark closing fence: 0-3 spaces, at least [minLength] of [fenceChar], then only spaces or tabs. */
internal fun isClosingFence(line: String, fenceChar: Char, minLength: Int): Boolean {
    var index = 0
    while (index < line.length && index < 3 && line[index] == ' ') index++
    var count = 0
    while (index < line.length && line[index] == fenceChar) {
        count++
        index++
    }
    if (count < minLength) return false
    return line.substring(index).all { it == ' ' || it == '\t' }
}

/** Splits top-level folds out of [markdown] with the Rust core. Without it [markdown] is one piece of text. */
internal fun splitMarkdownDetails(markdown: String): List<MarkdownDetailsSegment> {
    val whole = listOf(MarkdownDetailsSegment.Markdown(markdown, 0))
    if (!markdown.contains("<details", ignoreCase = true)) return whole
    val parts = DirectRichMarkdownUniFfi.splitDetailsOrNull(markdown) ?: return whole
    return parts.map { part ->
        val start = part.span.utf16Start.toInt()
        val fold = part.fold ?: return@map MarkdownDetailsSegment.Markdown(markdown.substring(start, part.span.utf16End.toInt()), start)
        val bodyStart = fold.body.utf16Start.toInt()
        MarkdownDetailsSegment.Details(
            summary = fold.summary.orEmpty(),
            body = markdown.substring(bodyStart, fold.body.utf16End.toInt()),
            open = fold.open,
            sourceOffset = start,
            bodyOffset = bodyStart,
        )
    }
}

/** Decodes common HTML entities in `<summary>` text, matching RN `decodeHtmlEntities`. */
internal fun decodeHtmlEntities(value: String): String =
    HTML_ENTITY.replace(value) { match ->
        val entity = match.value
        val decimal = match.groupValues[1]
        val hex = match.groupValues[2]
        when {
            decimal.isNotEmpty() -> decodeCodePoint(decimal.toIntOrNull(), entity)
            hex.isNotEmpty() -> decodeCodePoint(hex.toIntOrNull(16), entity)
            else -> when (entity.lowercase()) {
                "&amp;" -> "&"
                "&apos;" -> "'"
                "&gt;" -> ">"
                "&lt;" -> "<"
                "&nbsp;" -> "\u00A0"
                "&quot;" -> "\""
                else -> entity
            }
        }
    }

private fun decodeCodePoint(codePoint: Int?, fallback: String): String {
    if (codePoint == null || codePoint !in 0..0x10FFFF) return fallback
    return runCatching { String(Character.toChars(codePoint)) }.getOrDefault(fallback)
}
