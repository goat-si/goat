package si.goat.mobile.features.prs.review

import si.goat.mobile.features.threads.composer.ComposerReference
import si.goat.mobile.features.threads.composer.ComposerInsertion
import si.goat.mobile.features.threads.composer.contextLink

data class ReviewCommentTarget(
    val sectionId: String,
    val sectionTitle: String,
    val filePath: String,
    val lines: List<ReviewLine>,
    val startIndex: Int,
    val endIndex: Int,
) {
    val selectedLines: List<ReviewLine>
        get() {
            if (lines.isEmpty()) return emptyList()
            val start = startIndex.coerceIn(0, lines.lastIndex)
            val end = endIndex.coerceIn(0, lines.lastIndex)
            return lines.subList(minOf(start, end), maxOf(start, end) + 1)
        }
}

data class PendingReviewCommentRange(
    val sectionId: String,
    val filePath: String,
    val lineIndex: Int,
    val rowId: String,
)

data class ParsedReviewComment(
    val sectionId: String,
    val sectionTitle: String,
    val filePath: String,
    val startIndex: Int,
    val endIndex: Int,
    val rangeLabel: String,
    val comment: String,
    val diff: String,
    val fenceLanguage: String,
)

/**
 * reviewCommentSelection.ts:181-362.
 * Unified line number is newLineNumber ?: oldLineNumber
 * (getReviewUnifiedLineNumber, reviewCommentSelection.ts:181-183).
 */
object ReviewCommentFormat {
    private val blockPattern = Regex("<review_comment\\b([^>]*)>\\s*([\\s\\S]*?)</review_comment>")
    private val attributePattern = Regex("([A-Za-z][A-Za-z0-9_-]*)=\"([^\"]*)\"")
    private val digits = Regex("\\d+")

    fun rangeLabel(target: ReviewCommentTarget): String {
        val selected = target.selectedLines
        if (selected.isEmpty()) return "line"
        val firstNumber = unifiedLineNumber(selected.first())
        val lastNumber = unifiedLineNumber(selected.last())
        if (firstNumber == null || lastNumber == null || firstNumber > lastNumber) {
            return if (selected.size == 1) "line" else "${selected.size} lines"
        }
        val marker = changeMarker(selected.first().change)
        val consistent = if (selected.all { it.change == selected.first().change } && marker.isNotBlank()) marker else ""
        return if (firstNumber == lastNumber) "$consistent$firstNumber" else "$consistent$firstNumber to $consistent$lastNumber"
    }

    fun selectedDiff(target: ReviewCommentTarget): String {
        val selected = target.selectedLines
        val oldRange = hunkRange(selected) { it.oldLineNumber }
        val newRange = hunkRange(selected) { it.newLineNumber }
        val body = selected.joinToString("\n") { "${changeMarker(it.change)}${it.content}" }
        val header = "@@ -${oldRange.first},${oldRange.second} +${newRange.first},${newRange.second} @@"
        return header + "\n" + if (body.isNotEmpty()) body else " "
    }

    fun selectionLabel(target: ReviewCommentTarget?): String {
        if (target == null) return "No selection"
        val selected = target.selectedLines
        if (selected.isEmpty()) return "No selection"
        val firstNumber = unifiedLineNumber(selected.first())
        val lastNumber = unifiedLineNumber(selected.last())
        return when {
            selected.size == 1 -> if (firstNumber != null) "Line $firstNumber" else "File comment"
            firstNumber != null && lastNumber != null && firstNumber < lastNumber -> "Lines $firstNumber-$lastNumber"
            else -> "${selected.size} lines selected"
        }
    }

    fun escapeAttribute(value: String): String =
        value.replace("&", "&amp;").replace("\"", "&quot;").replace("<", "&lt;").replace(">", "&gt;")

    fun unescapeAttribute(value: String): String =
        value.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&amp;", "&")

    fun formatContext(target: ReviewCommentTarget, comment: String): String =
        formatContext(target.contextRecord(comment))

    internal fun formatContext(record: ComposerContextRecord): String {
        val diff = record.diff.orEmpty()
        val fence = "`".repeat(maxOf(3, longestBacktickRun(diff) + 1))
        return buildString {
            append("<review_comment")
            append(" sectionId=\"${escapeAttribute(requireNotNull(record.sectionId))}\"")
            append(" sectionTitle=\"${escapeAttribute(record.sectionTitle.orEmpty())}\"")
            append(" filePath=\"${escapeAttribute(requireNotNull(record.filePath))}\"")
            append(" startIndex=\"${record.startIndex}\"")
            append(" endIndex=\"${record.endIndex}\"")
            append(" rangeLabel=\"${escapeAttribute(record.rangeLabel.orEmpty())}\"")
            append(">\n")
            append(record.text.orEmpty())
            append("\n")
            append(fence)
            append("diff\n")
            append(diff)
            append("\n")
            append(fence)
            append("\n</review_comment>")
        }
    }

    fun parse(block: String): ParsedReviewComment? {
        val match = blockPattern.find(block) ?: return null
        val attributes = readAttributes(match.groupValues[1])
        val filePath = attributes["filePath"]?.trim().orEmpty()
        val sectionId = attributes["sectionId"]?.trim().orEmpty()
        val start = readNonNegative(attributes["startIndex"])
        val end = readNonNegative(attributes["endIndex"])
        if (filePath.isEmpty() || sectionId.isEmpty() || start == null || end == null) return null
        val body = extractFence(match.groupValues[2])
        return ParsedReviewComment(
            sectionId = sectionId,
            sectionTitle = attributes["sectionTitle"]?.trim().orEmpty().ifEmpty { "Review" },
            filePath = filePath,
            startIndex = minOf(start, end),
            endIndex = maxOf(start, end),
            rangeLabel = attributes["rangeLabel"]?.trim().orEmpty().ifEmpty { "line" },
            comment = body.text,
            diff = body.contents,
            fenceLanguage = body.language,
        )
    }

    internal fun unifiedLineNumber(line: ReviewLine): Int? = line.newLineNumber ?: line.oldLineNumber

    private fun changeMarker(change: ReviewChange): String = when (change) {
        ReviewChange.ADD -> "+"
        ReviewChange.DELETE -> "-"
        ReviewChange.CONTEXT -> " "
    }

    private fun hunkRange(lines: List<ReviewLine>, number: (ReviewLine) -> Int?): Pair<Int, Int> {
        val numbered = lines.filter { number(it) != null }
        if (numbered.isEmpty()) return 0 to 0
        return (number(numbered.first()) ?: 0) to numbered.size
    }

    private fun longestBacktickRun(value: String): Int {
        var best = 0
        var run = 0
        for (char in value) {
            if (char == '`') {
                run += 1
                if (run > best) best = run
            } else {
                run = 0
            }
        }
        return best
    }

    private fun readAttributes(raw: String): Map<String, String> {
        val values = linkedMapOf<String, String>()
        for (match in attributePattern.findAll(raw)) {
            values[match.groupValues[1]] = unescapeAttribute(match.groupValues[2])
        }
        return values
    }

    private fun readNonNegative(value: String?): Int? {
        if (value == null || !digits.matches(value)) return null
        return value.toIntOrNull()
    }

    private data class FenceBody(val text: String, val language: String, val contents: String)

    private fun extractFence(rawBody: String): FenceBody {
        data class Hit(val index: Int, val language: String, val contents: String)
        var last: Hit? = null
        var index = 0
        while (index < rawBody.length) {
            if (rawBody[index] != '`') {
                index += 1
                continue
            }
            var fenceEnd = index
            while (fenceEnd < rawBody.length && rawBody[fenceEnd] == '`') fenceEnd += 1
            val fenceLength = fenceEnd - index
            if (fenceLength < 3) {
                index = fenceEnd
                continue
            }
            var cursor = fenceEnd
            while (cursor < rawBody.length && rawBody[cursor] != '`' && !rawBody[cursor].isWhitespace()) cursor += 1
            val language = rawBody.substring(fenceEnd, cursor)
            while (cursor < rawBody.length && rawBody[cursor] != '\n') cursor += 1
            if (cursor >= rawBody.length) break
            val contentStart = cursor + 1
            val closer = "\n" + "`".repeat(fenceLength)
            val closeAt = rawBody.indexOf(closer, contentStart)
            if (closeAt >= 0) last = Hit(index, language, rawBody.substring(contentStart, closeAt))
            index = fenceEnd
        }
        val hit = last ?: return FenceBody(rawBody.trim(), "diff", "")
        return FenceBody(rawBody.substring(0, hit.index).trim(), hit.language.trim().ifEmpty { "diff" }, hit.contents)
    }
}

/** apps/mobile/src/state/use-composer-drafts.ts:269-318 and packages/contracts/src/composerContext.ts:190-200. */
data class ComposerContextRecord(
    override val kind: String,
    override val contextId: String,
    val label: String,
    override val screenshotContextId: String? = null,
    val sectionId: String? = null,
    val sectionTitle: String? = null,
    val filePath: String? = null,
    val startIndex: Int? = null,
    val endIndex: Int? = null,
    val rangeLabel: String? = null,
    val text: String? = null,
    val diff: String? = null,
    val fenceLanguage: String? = null,
) : ComposerReference

/** packages/shared/src/composerContextLegacy.ts:239-256 and composerContextReferences.ts:94-114.
 * Build the record directly so comment text containing markup stays data.
 */
internal fun ReviewCommentTarget.contextRecord(comment: String): ComposerContextRecord {
    val range = ReviewCommentFormat.rangeLabel(this)
    val basename = filePath.substringAfterLast('/').substringAfterLast('\\')
    val label = "$basename $range".replace(Regex("""[\[\]\\\s]+"""), " ").trim().take(200)
        .dropLastWhile { it.isHighSurrogate() }
    return ComposerContextRecord(
        kind = "review-comment",
        contextId = java.util.UUID.randomUUID().toString(),
        label = label,
        sectionId = sectionId,
        sectionTitle = sectionTitle.trim().ifEmpty { "Review" },
        filePath = filePath,
        startIndex = minOf(startIndex, endIndex),
        endIndex = maxOf(startIndex, endIndex),
        rangeLabel = range,
        text = comment.trim(),
        diff = ReviewCommentFormat.selectedDiff(this),
        fenceLanguage = "diff",
    )
}

/** packages/shared/src/composerContextLegacySend.ts:9-26. Resolve only structured review links. */
internal fun ComposerInsertion<ComposerContextRecord>.expandedReviewText(end: Int = text.length): String {
    val byId = records.associateBy { it.contextId }
    return contextLink.replace(text.take(end)) { match ->
        val record = byId[match.groupValues[1]]
        if (record?.kind == "review-comment" && record.filePath != null && record.sectionId != null) {
            ReviewCommentFormat.formatContext(record)
        } else match.value
    }
}
