package si.goat.mobile.features.reviewdecisions

/**
 * Word-level ranges inside a changed line.
 * Anchor: reviewWordDiffs.ts:16-168.
 */
object ReviewWordDiff {
    private const val MAX_LINE_LENGTH = 1_000

    fun ranges(oldText: String, newText: String): Pair<List<IntRange>, List<IntRange>> {
        val oldLine = stripOneTrailingNewline(oldText)
        val newLine = stripOneTrailingNewline(newText)
        if (oldLine.length > MAX_LINE_LENGTH || newLine.length > MAX_LINE_LENGTH || (oldLine.isEmpty() && newLine.isEmpty())) {
            return emptyList<IntRange>() to emptyList()
        }
        val operations = diffTokens(tokenize(oldLine), tokenize(newLine))
        if (operations.isEmpty()) return emptyList<IntRange>() to emptyList()
        val deletion = mutableListOf<Span>()
        val addition = mutableListOf<Span>()
        operations.forEachIndexed { index, operation ->
            val isLast = index == operations.lastIndex
            when {
                !operation.added && !operation.removed -> {
                    pushOrJoin(deletion, operation.value, neutral = true, isLast = isLast)
                    pushOrJoin(addition, operation.value, neutral = true, isLast = isLast)
                }
                operation.removed -> pushOrJoin(deletion, operation.value, neutral = false, isLast = isLast)
                else -> pushOrJoin(addition, operation.value, neutral = false, isLast = isLast)
            }
        }
        return spansToRanges(deletion) to spansToRanges(addition)
    }

    private class Span(val kind: Int, var value: String)
    private class Operation(val value: String, val added: Boolean, val removed: Boolean)

    private fun pushOrJoin(spans: MutableList<Span>, value: String, neutral: Boolean, isLast: Boolean) {
        val last = spans.lastOrNull()
        if (last == null || isLast) {
            spans += Span(if (neutral) 0 else 1, value)
            return
        }
        val lastNeutral = last.kind == 0
        if (neutral == lastNeutral || (neutral && value.length == 1 && !lastNeutral)) {
            last.value += value
        } else {
            spans += Span(if (neutral) 0 else 1, value)
        }
    }

    private fun spansToRanges(spans: List<Span>): List<IntRange> {
        val ranges = mutableListOf<IntRange>()
        var offset = 0
        for (span in spans) {
            val next = offset + span.value.length
            if (span.kind == 1 && span.value.isNotEmpty()) ranges += (offset until next)
            offset = next
        }
        return mergeNearby(ranges)
    }

    private fun mergeNearby(ranges: List<IntRange>): List<IntRange> {
        if (ranges.size <= 1) return ranges
        val merged = mutableListOf<IntRange>()
        for (range in ranges) {
            val previous = merged.lastOrNull()
            if (previous != null && range.first - (previous.last + 1) <= 1) {
                merged[merged.lastIndex] = previous.first until (range.last + 1)
            } else {
                merged += range
            }
        }
        return merged
    }

    private fun tokenize(value: String): List<String> {
        val tokens = mutableListOf<String>()
        var index = 0
        while (index < value.length) {
            val start = index
            val codePoint = value.codePointAt(index)
            index += Character.charCount(codePoint)
            when {
                codePoint == '\n'.code || (codePoint == '\r'.code && index < value.length && value[index] == '\n') -> {
                    if (codePoint == '\r'.code) index += 1
                }
                isWordChar(codePoint) -> {
                    while (index < value.length && isWordChar(value.codePointAt(index))) {
                        index += Character.charCount(value.codePointAt(index))
                    }
                }
                isInlineWhitespace(codePoint) -> {
                    while (index < value.length && isInlineWhitespace(value.codePointAt(index))) {
                        index += Character.charCount(value.codePointAt(index))
                    }
                }
            }
            tokens += value.substring(start, index)
        }
        return tokens
    }

    private fun isWordChar(codePoint: Int): Boolean = when {
        codePoint in 'a'.code..'z'.code || codePoint in 'A'.code..'Z'.code || codePoint in '0'.code..'9'.code -> true
        codePoint == '_'.code || codePoint == 0x00AD -> true
        codePoint in 0x00C0..0x00D6 || codePoint in 0x00D8..0x00F6 -> true
        codePoint in 0x00F8..0x02C6 || codePoint in 0x02C8..0x02D7 || codePoint in 0x02DE..0x02FF -> true
        codePoint in 0x1E00..0x1EFF -> true
        else -> false
    }

    private fun isInlineWhitespace(codePoint: Int): Boolean {
        if (codePoint == '\n'.code || codePoint == '\r'.code) return false
        return codePoint == 0x00A0 || codePoint == 0xFEFF || Character.isWhitespace(codePoint)
    }

    private fun diffTokens(oldTokens: List<String>, newTokens: List<String>): List<Operation> {
        val oldCount = oldTokens.size
        val newCount = newTokens.size
        val scores = Array(oldCount + 1) { IntArray(newCount + 1) }
        for (oldIndex in oldCount - 1 downTo 0) {
            for (newIndex in newCount - 1 downTo 0) {
                scores[oldIndex][newIndex] = if (oldTokens[oldIndex] == newTokens[newIndex]) {
                    scores[oldIndex + 1][newIndex + 1] + 1
                } else {
                    maxOf(scores[oldIndex + 1][newIndex], scores[oldIndex][newIndex + 1])
                }
            }
        }
        val operations = mutableListOf<Operation>()
        fun emit(value: String, added: Boolean, removed: Boolean) {
            val last = operations.lastOrNull()
            if (last != null && last.added == added && last.removed == removed) {
                operations[operations.lastIndex] = Operation(last.value + value, added, removed)
            } else {
                operations += Operation(value, added, removed)
            }
        }
        var oldIndex = 0
        var newIndex = 0
        while (oldIndex < oldCount && newIndex < newCount) {
            if (oldTokens[oldIndex] == newTokens[newIndex]) {
                emit(oldTokens[oldIndex], added = false, removed = false)
                oldIndex += 1
                newIndex += 1
            } else if (scores[oldIndex + 1][newIndex] >= scores[oldIndex][newIndex + 1]) {
                emit(oldTokens[oldIndex], added = false, removed = true)
                oldIndex += 1
            } else {
                emit(newTokens[newIndex], added = true, removed = false)
                newIndex += 1
            }
        }
        while (oldIndex < oldCount) {
            emit(oldTokens[oldIndex], added = false, removed = true)
            oldIndex += 1
        }
        while (newIndex < newCount) {
            emit(newTokens[newIndex], added = true, removed = false)
            newIndex += 1
        }
        return operations
    }
}
