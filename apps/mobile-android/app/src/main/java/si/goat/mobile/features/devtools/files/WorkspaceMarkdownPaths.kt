package si.goat.mobile.features.devtools.files

import java.net.URLDecoder
import si.goat.mobile.features.richcontent.markdown.MARKDOWN_TABLE_DIVIDER
import si.goat.mobile.features.richcontent.markdown.parseMarkdownFileLink

/** Rewrites the relative paths a Markdown file names so that they start at the workspace folder. */
internal object WorkspaceMarkdownPaths {
    private val FENCE = Regex("""^\s{0,3}(`{3,}|~{3,})(.*)$""")
    private val QUOTE = Regex("""^\s{0,3}>""")
    private val HEADING = Regex("""^\s{0,3}#{1,6}(\s|$)""")
    private val BLOCK_START = Regex("""^\s{0,3}#{1,6}(\s|$)|^\s*([-*+]|\d{1,9}[.)])\s""")
    // A scheme such as "https:", but not a file position such as "App.kt:12".
    private val SCHEME = Regex("""^[A-Za-z][A-Za-z0-9+.-]*:(?!\d)""")

    /** Reads whole blocks, as the renderer does: a link's label may wrap, but a stray bracket stays within its block. */
    fun rebase(markdown: String, documentPath: String): String {
        val folder = documentPath.trim('/').split('/').dropLast(1).filter { it.isNotEmpty() }
        val out = mutableListOf<String>()
        val block = mutableListOf<String>()
        fun endBlock() {
            if (block.isNotEmpty()) out += rebaseBlock(block.joinToString("\n"), folder)
            block.clear()
        }
        var fence: String? = null
        var inTable = false
        val lines = markdown.split("\n")
        lines.forEachIndexed { index, line ->
            val marker = FENCE.matchEntire(line.removeSuffix("\r"))
            val open = fence
            if (open != null) {
                if (marker != null && marker.groupValues[1].startsWith(open) && marker.groupValues[2].isBlank()) fence = null
                out += line
            } else if (marker != null && !(marker.groupValues[1][0] == '`' && '`' in marker.groupValues[2])) {
                endBlock()
                fence = marker.groupValues[1]
                out += line
            } else {
                val next = lines.getOrNull(index + 1)?.removeSuffix("\r")
                inTable = '|' in line && (inTable || (next != null && MARKDOWN_TABLE_DIVIDER.matches(next)))
                val startsQuote = QUOTE.containsMatchIn(line) && block.lastOrNull()?.let(QUOTE::containsMatchIn) != true
                if (inTable || startsQuote || line.isBlank() || BLOCK_START.containsMatchIn(line)) endBlock()
                block += line
                if (inTable || HEADING.containsMatchIn(line)) endBlock()
            }
        }
        endBlock()
        return out.joinToString("\n")
    }

    /** The workspace path an image source names, or null for a web, data, home or absolute source. */
    fun workspacePath(source: String): String? {
        if (!isRelative(source)) return null
        val path = source.substringBefore('?').substringBefore('#').removePrefix("./")
        return runCatching { URLDecoder.decode(path.replace("+", "%2B"), "UTF-8") }.getOrDefault(path)
    }

    private fun isRelative(target: String): Boolean =
        target.isNotBlank() && target[0] !in "#/~\\?" && !SCHEME.containsMatchIn(target)

    private fun rebaseBlock(line: String, folder: List<String>): String {
        if ("](" !in line) return line
        val out = StringBuilder(line.length + 32)
        val openBrackets = ArrayDeque<Boolean>()
        var i = 0
        while (i < line.length) {
            val c = line[i]
            when {
                c == '\\' && i + 1 < line.length -> {
                    out.append(line, i, i + 2)
                    i += 2
                }
                c == '`' -> {
                    val end = codeSpanEnd(line, i)
                    out.append(line, i, end)
                    i = end
                }
                c == ']' && line.getOrNull(i + 1) == '(' && openBrackets.isNotEmpty() -> {
                    val isImage = openBrackets.removeLast()
                    val target = targetRange(line, i + 2)
                    out.append(line, i, target.first).append(rebaseTarget(line.substring(target), isImage, folder))
                    i = target.last + 1
                }
                else -> {
                    if (c == '[') openBrackets.addLast(i > 0 && line[i - 1] == '!') else if (c == ']') openBrackets.removeLastOrNull()
                    out.append(c)
                    i++
                }
            }
        }
        return out.toString()
    }

    /** Past the code span that starts at [start], or past its backticks when it never closes. */
    private fun codeSpanEnd(line: String, start: Int): Int {
        var open = start
        while (open < line.length && line[open] == '`') open++
        val ticks = line.substring(start, open)
        var at = line.indexOf(ticks, open)
        while (at >= 0) {
            var end = at
            while (end < line.length && line[end] == '`') end++
            if (end - at == ticks.length) return end
            at = line.indexOf(ticks, end)
        }
        return open
    }

    private fun targetRange(line: String, from: Int): IntRange {
        var start = from
        while (start < line.length && line[start].isWhitespace()) start++
        if (line.getOrNull(start) == '<') {
            val close = line.indexOf('>', start)
            if (close > 0) return start + 1 until close
        }
        var depth = 0
        var end = start
        while (end < line.length && !line[end].isWhitespace()) {
            if (line[end] == '(') depth++
            if (line[end] == ')' && depth-- == 0) break
            end += if (line[end] == '\\') 2 else 1
        }
        return start until minOf(end, line.length)
    }

    private fun rebaseTarget(target: String, isImage: Boolean, folder: List<String>): String {
        if (!isRelative(target) || (!isImage && parseMarkdownFileLink(target) == null)) return target
        val pathEnd = target.indexOfFirst { it == '?' || it == '#' }.let { if (it < 0) target.length else it }
        val segments = folder.toMutableList()
        for (segment in target.substring(0, pathEnd).replace('\\', '/').split('/')) {
            when (segment) {
                "", "." -> Unit
                // A path that leaves the workspace stays as written; the browser cannot open it.
                ".." -> if (segments.removeLastOrNull() == null) return target
                else -> segments += segment
            }
        }
        if (segments.isEmpty()) return target
        // "./" keeps a bare folder or file name recognizable as a file link.
        return (if (isImage) "" else "./") + segments.joinToString("/") + target.substring(pathEnd)
    }
}
