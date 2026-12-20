package si.goat.mobile.features.richcontent.chart

import si.goat.mobile.features.richcontent.genui.GenUiJsonValue
import si.goat.mobile.features.richcontent.genui.GenUiValidationException
import si.goat.mobile.features.richcontent.genui.parseStrictGenUiJson

/**
 * Shared strict RFC 8259 JSON reader bridge (delegating to [parseStrictGenUiJson]) plus the
 * O(n) streaming partial-JSON repairer ported from `packages/shared/src/chartJson.ts`.
 */

internal const val CHART_MAX_JSON_DEPTH = 32

internal sealed interface RawJsonReadResult {
    data class Ok(val value: GenUiJsonValue) : RawJsonReadResult
    data class Error(val message: String) : RawJsonReadResult
}

internal fun safeReadJson(raw: String, maxBytes: Int = CHART_JSON_MAX_BYTES): RawJsonReadResult = try {
    RawJsonReadResult.Ok(parseStrictGenUiJson(raw, maxBytes = maxBytes, maxDepth = CHART_MAX_JSON_DEPTH))
} catch (e: GenUiValidationException) {
    RawJsonReadResult.Error(e.message)
}

private fun isAsciiWhitespace(ch: Char): Boolean = ch == ' ' || ch == '\t' || ch == '\n' || ch == '\r'

private fun countPrecedingBackslashes(text: String, idx: Int): Int {
    var count = 0
    var j = idx - 1
    while (j >= 0 && text[j] == '\\') {
        count++
        j--
    }
    return count
}

private fun findMatchingOpenQuoteBackward(text: String, closeQuoteIdx: Int): Int {
    if ((countPrecedingBackslashes(text, closeQuoteIdx) and 1) == 1) return -1
    var i = closeQuoteIdx - 1
    while (i >= 0) {
        if (text[i] == '"') {
            val backslashes = countPrecedingBackslashes(text, i)
            if ((backslashes and 1) == 0) return i
            i -= backslashes + 1
            continue
        }
        i--
    }
    return -1
}

private fun prevNonWs(text: String, from: Int): Int {
    var i = from
    while (i >= 0 && isAsciiWhitespace(text[i])) i--
    return i
}

private fun walkDigitsWithSignBackward(text: String, lastDigitIdx: Int): Int {
    if (lastDigitIdx < 0 || text[lastDigitIdx] !in '0'..'9') return -1
    var k = lastDigitIdx
    while (k >= 0 && text[k] in '0'..'9') k--
    if (k >= 0 && text[k] == '-') k--
    return k + 1
}

private fun stripTrailingDanglingKeyColon(text: String): String {
    val colon = prevNonWs(text, text.length - 1)
    if (colon < 0 || text[colon] != ':') return text
    val closeQuote = prevNonWs(text, colon - 1)
    if (closeQuote < 0 || text[closeQuote] != '"') return text
    val openQuote = findMatchingOpenQuoteBackward(text, closeQuote)
    if (openQuote < 0) return text
    val before = prevNonWs(text, openQuote - 1)
    return when {
        before >= 0 && text[before] == ',' -> text.substring(0, before)
        before < 0 || text[before] == '{' -> text.substring(0, before + 1)
        else -> text
    }
}

private fun stripTrailingBareObjectKey(text: String): String {
    val closeQuote = prevNonWs(text, text.length - 1)
    if (closeQuote < 0 || text[closeQuote] != '"') return text
    val openQuote = findMatchingOpenQuoteBackward(text, closeQuote)
    if (openQuote < 0) return text
    val before = prevNonWs(text, openQuote - 1)
    return if (before >= 0 && (text[before] == '{' || text[before] == ',')) {
        text.substring(0, before + 1)
    } else {
        text
    }
}

private fun stripTrailingIncompleteNumber(text: String): String {
    val i = text.length - 1
    if (i < 0) return text
    val matchedStart = when (val last = text[i]) {
        '+', '-' -> {
            val prev = i - 1
            if (prev >= 0 && (text[prev] == 'e' || text[prev] == 'E')) {
                walkDigitsWithSignBackward(text, prev - 1)
            } else if (last == '-') {
                i
            } else {
                -1
            }
        }
        '.', 'e', 'E' -> walkDigitsWithSignBackward(text, i - 1)
        else -> -1
    }
    if (matchedStart < 0) return text
    val before = prevNonWs(text, matchedStart - 1)
    return if (before >= 0 && text[before] in ",:[") text.substring(0, before + 1) else text
}

private fun stripTrailingPartialKeyword(text: String): String {
    var i = text.length - 1
    if (i < 0) return text
    while (i >= 0 && (text[i] in 'a'..'z' || text[i] in 'A'..'Z' || text[i] == '_')) i--
    val tokenStart = i + 1
    if (tokenStart >= text.length) return text
    val token = text.substring(tokenStart)
    if (token == "true" || token == "false" || token == "null") return text
    val before = prevNonWs(text, tokenStart - 1)
    return if (before >= 0 && text[before] in ",:[") text.substring(0, before + 1) else text
}

private fun stripTrailingComma(text: String): String {
    val end = prevNonWs(text, text.length - 1)
    return if (end >= 0 && text[end] == ',') text.substring(0, end) else text
}

private data class BracketScanState(
    val openStack: ArrayList<Char>,
    val inString: Boolean,
    val escaped: Boolean,
)

private fun scanOpenBrackets(input: String): BracketScanState {
    val stack = ArrayList<Char>()
    var inString = false
    var escaped = false
    for (i in input.indices) {
        val ch = input[i]
        if (inString) {
            if (escaped) escaped = false
            else if (ch == '\\') escaped = true
            else if (ch == '"') inString = false
            continue
        }
        when (ch) {
            '"' -> inString = true
            '{', '[' -> stack.add(ch)
            '}', ']' -> {
                val expected = if (ch == '}') '{' else '['
                if (stack.isNotEmpty() && stack[stack.lastIndex] == expected) {
                    stack.removeAt(stack.lastIndex)
                }
            }
        }
    }
    return BracketScanState(openStack = stack, inString = inString, escaped = escaped)
}

/**
 * O(n) partial-JSON repairer for streaming `chart-json` fences.
 * Closes open strings/arrays/objects and trims dangling commas, colons,
 * partial keys, or incomplete numeric/literal tokens.
 */
fun tryRepairPartialJson(raw: String): String? {
    val input = raw.trim()
    if (input.isEmpty() || (input[0] != '{' && input[0] != '[')) return null

    val initial = scanOpenBrackets(input)
    var candidate = input
    if (initial.inString) {
        if (initial.escaped) candidate = candidate.substring(0, candidate.length - 1)
        candidate += "\""
    }

    for (pass in 0 until 4) {
        val prev = candidate
        candidate = candidate.trimEnd()
        candidate = stripTrailingIncompleteNumber(candidate)
        candidate = stripTrailingPartialKeyword(candidate)
        candidate = stripTrailingDanglingKeyColon(candidate)
        if (initial.openStack.isNotEmpty() && initial.openStack[initial.openStack.lastIndex] == '{') {
            candidate = stripTrailingBareObjectKey(candidate)
        }
        candidate = stripTrailingComma(candidate)
        if (candidate == prev) break
    }

    val finalScan = scanOpenBrackets(candidate)
    val sb = StringBuilder(candidate.length + finalScan.openStack.size + 1)
    sb.append(candidate)
    if (finalScan.inString) sb.append('"')
    for (i in finalScan.openStack.lastIndex downTo 0) {
        sb.append(if (finalScan.openStack[i] == '{') '}' else ']')
    }
    return sb.toString()
}
