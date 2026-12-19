package si.goat.mobile.core

/** Extract only a bounded, plain first line from a host-redacted alert preview. */
internal fun alertPreviewLine(input: String?): String? {
    if (input.isNullOrEmpty()) return null
    val head = input.take(512)
    val lines = head.split('\n')
    var fenced = false
    lines.forEachIndexed { index, raw ->
        var line = raw.trim()
        if (line.startsWith("```") || line.startsWith("~~~")) {
            fenced = !fenced
        } else if (!fenced && !Regex("^([-*_])(\\s*\\1){2,}\\s*$").matches(line)) {
            val prefix = Regex("^(?:#+\\s*|>+\\s*|[-*+•]\\s+|\\[[ xX]\\]\\s+|\\d+[.)]\\s+)")
            while (true) {
                val next = line.replaceFirst(prefix, "")
                if (next == line) break
                line = next
            }
            line = line.replace(Regex("!?\\[([^]]*)]\\([^)]*\\)"), "$1")
                .replace(Regex("[*_~`\\[\\]]"), "")
                .replace(Regex("[\\s\\p{Cc}]+"), " ").trim()
            if (line.isNotEmpty()) {
                val points = line.codePoints().toArray()
                val more = index == lines.lastIndex && head.length < input.length
                if (points.size <= 160 && !more) return line
                return String(points, 0, minOf(points.size, 159)).trimEnd() + "…"
            }
        }
    }
    return null
}
