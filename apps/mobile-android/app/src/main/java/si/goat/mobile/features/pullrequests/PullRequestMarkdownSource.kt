package si.goat.mobile.features.pullrequests

/** Shared by PR comments and descriptions so fence boundaries and task offsets use the same source. */
internal class PullRequestMarkdownSource(private val source: String) {
    val lines = splitLinesWithOffsets(source)

    data class FencedCode(val language: String?, val code: String, val nextLine: Int)

    fun startsFence(index: Int): Boolean = parseFenceLine(lines[index].first) != null

    fun fencedCodeAt(index: Int): FencedCode? {
        val opener = parseFenceLine(lines[index].first) ?: return null
        val language = opener.info.trimStart().takeWhile { !it.isWhitespace() }.ifEmpty { null }
        val first = index + 1
        var end = first
        while (end < lines.size) {
            val candidate = parseFenceLine(lines[end].first)
            if (candidate != null && candidate.closes(opener)) break
            end++
        }
        // Keep whitespace and internal CRLFs, excluding only the line break before a closer.
        val code = if (first == end) {
            ""
        } else {
            val (lastLine, offset) = lines[end - 1]
            source.substring(lines[first].second, offset + lastLine.length)
        }
        return FencedCode(language, code, if (end < lines.size) end + 1 else end)
    }

    private data class Fence(val marker: Char, val length: Int, val info: String) {
        fun closes(opener: Fence): Boolean =
            marker == opener.marker && length >= opener.length && info.all { it == ' ' || it == '\t' }
    }

    // Scan the longest run once, even on a long line with invalid info.
    private fun parseFenceLine(line: String): Fence? {
        var start = 0
        while (start < 3 && line.getOrNull(start) == ' ') start++
        val marker = line.getOrNull(start) ?: return null
        if (marker != '`' && marker != '~') return null
        var end = start
        while (end < line.length && line[end] == marker) end++
        if (end - start < 3) return null
        val info = line.substring(end)
        if ('\r' in info || (marker == '`' && '`' in info)) return null
        return Fence(marker, end - start, info)
    }

    private fun splitLinesWithOffsets(source: String): List<Pair<String, Int>> {
        val result = mutableListOf<Pair<String, Int>>()
        var start = 0
        var i = 0
        while (i < source.length) {
            if (source[i] == '\n') {
                val end = if (i > start && source[i - 1] == '\r') i - 1 else i
                result.add(source.substring(start, end) to start)
                start = i + 1
            }
            i++
        }
        if (start <= source.length) {
            result.add(source.substring(start) to start)
        }
        return result
    }
}
