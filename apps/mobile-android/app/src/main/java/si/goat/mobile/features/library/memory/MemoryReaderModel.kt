package si.goat.mobile.features.library.memory

/** RN features/library/hostMemoryReader.ts:7-24. */
data class MemoryFactMeta(val observed: String? = null, val source: String? = null, val superseded: String? = null)
data class MemoryReadLine(val text: String, val kind: String, val meta: MemoryFactMeta? = null)
data class MemoryReadView(val title: String?, val lines: List<MemoryReadLine>)

/** RN features/library/hostMemoryReader.ts:51-146. */
fun prepareMemoryReadView(content: String): MemoryReadView {
    val input = content.removePrefix("\uFEFF").replace("\r\n", "\n").replace('\r', '\n').split('\n')
    var index = 0
    var title: String? = null
    if (input.firstOrNull()?.trimEnd() == "---") {
        val close = (1 until input.size).firstOrNull { input[it].trimEnd() == "---" || input[it].trimEnd() == "..." }
        if (close != null) {
            for (line in input.subList(1, close)) {
                val value = Regex("^(title|name):\\s*(.+)$").find(line)?.groupValues?.get(2)?.trim()?.trim('"', '\'')?.trim()
                if (title == null && !value.isNullOrEmpty()) title = value
            }
            index = close + 1
        }
    }
    val out = mutableListOf<MemoryReadLine>()
    var fence: String? = null
    var pending: MemoryFactMeta? = null
    var inComment = false
    for (i in index until input.size) {
        var raw = input[i]
        if (fence != null) {
            val trimmed = raw.trim()
            if (trimmed.startsWith(fence) && trimmed.all { it == '`' || it == '~' }) fence = null else out.add(MemoryReadLine(raw, "code"))
            continue
        }
        if (inComment) {
            val close = raw.indexOf("-->")
            if (close < 0) continue
            inComment = false; raw = raw.substring(close + 3)
            if (raw.isBlank()) continue
        }
        val opening = Regex("^\\s{0,3}(`{3,}|~{3,})").find(raw)
        if (opening != null) { fence = opening.groupValues[1]; pending = null; continue }
        if ((raw.startsWith("    ") || raw.startsWith('\t')) && (out.isEmpty() || out.last().text.isEmpty() || out.last().kind == "code")) { out.add(MemoryReadLine(raw, "code")); continue }
        var meta: MemoryFactMeta? = null
        val tokenPattern = Regex("(`+)[^`]*?\\1|<!--.*?-->")
        var text = tokenPattern.replace(raw) { match ->
            val value = match.value
            if (!value.startsWith("<!--")) value else {
                val tokens = value.removePrefix("<!--").removeSuffix("-->").trim().split(Regex("\\s+"))
                var observed: String? = null; var source: String? = null; var superseded: String? = null
                for (token in tokens) { val pair = token.split(':', limit = 2); if (pair.size == 2 && pair[1].isNotEmpty()) when (pair[0].lowercase()) { "observed" -> if (observed == null) observed = pair[1]; "src", "source" -> if (source == null) source = pair[1]; "superseded" -> if (superseded == null) superseded = pair[1] } }
                if (observed != null || source != null || superseded != null) meta = MemoryFactMeta(observed, source, superseded)
                " "
            }
        }.replace(Regex("[ \\t]{2,}"), " ").trimEnd()
        val masked = Regex("(`+)[^`]*?\\1").replace(text) { " ".repeat(it.value.length) }
        val open = masked.indexOf("<!--")
        if (open >= 0) { text = text.substring(0, open).trimEnd(); inComment = true }
        if (text.isBlank() && (raw.contains("<!--") || inComment)) { pending = meta ?: pending; continue }
        if (text.isBlank()) { if (out.isNotEmpty() && out.last().text.isNotEmpty()) out.add(MemoryReadLine("", "text")); continue }
        val heading = Regex("^\\s*#{1,6}\\s+(.+?)\\s*#*\\s*$").find(text)
        val bullet = Regex("^\\s*(?:[-*+]|\\d+\\.)\\s+(.+)$").find(text)
        when {
            heading != null -> { val value = heading.groupValues[1]; if (!(out.isEmpty() && title != null && value == title)) out.add(MemoryReadLine(value, "heading")); pending = null }
            bullet != null -> { out.add(MemoryReadLine("• ${bullet.groupValues[1].trim()}", "bullet", meta ?: pending)); pending = null }
            else -> { out.add(MemoryReadLine(text.trim(), "text", meta)); pending = null }
        }
    }
    while (out.lastOrNull()?.text == "") out.removeAt(out.lastIndex)
    return MemoryReadView(title, out)
}
