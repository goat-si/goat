package si.goat.mobile.features.devtools.files

import si.goat.mobile.features.devtools.FileLineItem
import si.goat.mobile.features.devtools.FileLineSliceItem
import si.goat.mobile.features.devtools.FilePreviewResult

/** Find in the open file. */
data class FileFindState(
    val query: String = "",
    val matches: List<FileFindMatch> = emptyList(),
    val current: Int = 0,
    /** There are more matches than are kept. */
    val limited: Boolean = false,
) {
    val match: FileFindMatch? get() = matches.getOrNull(current)
}

/** One match: its line from 1, and its characters in that line. */
data class FileFindMatch(val line: Int, val range: IntRange)

internal object FileFind {
    const val MAX_MATCHES = 1_000

    fun search(text: String, query: String): FileFindState {
        if (query.isEmpty()) return FileFindState()
        val matches = ArrayList<FileFindMatch>()
        var line = 1
        var lineStart = 0
        var at = text.indexOf(query, ignoreCase = true)
        while (at >= 0) {
            if (matches.size == MAX_MATCHES) return FileFindState(query, matches, limited = true)
            var lineEnd = text.indexOf('\n', lineStart)
            while (lineEnd in 0 until at) {
                line++
                lineStart = lineEnd + 1
                lineEnd = text.indexOf('\n', lineStart)
            }
            matches += FileFindMatch(line, (at - lineStart) until (at - lineStart + query.length))
            at = text.indexOf(query, at + query.length, ignoreCase = true)
        }
        return FileFindState(query, matches)
    }

    /** The page of [text] that holds [line], cut on the phone so moving between matches does not ask the computer again. */
    fun page(preview: FilePreviewResult, text: String, line: Int): FilePreviewResult {
        val lines = text.lines()
        val start = FilesBrowserViewModel.pageStartForLine(line.coerceIn(1, lines.size))
        val end = minOf(start + FilesBrowserViewModel.MAX_PREVIEW_WINDOW_LINES - 1, lines.size)
        val slice = FileLineSliceItem(
            path = preview.meta.path,
            startLine = start,
            endLine = end,
            totalLines = maxOf(lines.size, preview.meta.totalLines),
            isBinary = false,
            hasMore = end < lines.size || preview.meta.truncated,
            lines = lines.subList(start - 1, end).mapIndexed { index, content -> FileLineItem(start + index, content) },
        )
        return preview.copy(slice = slice)
    }
}
