package si.goat.mobile.core.rpc

/**
 * Kotlin copy of Rust `strip_leaf_directives` (crates/goat2-contracts/src/leaf_directives.rs) for builds without the native
 * library. A line that is only `::name{...}` is an engine's own directive and nothing for a person, except the
 * `::artifact-template{...}` that GOAT draws.
 */
internal object LeafDirectives {
    private const val SUPPORTED = "artifact-template"
    private val FENCE = Regex("^ {0,3}(`{3,}(?!.*`)|~{3,})(.*)$")
    private val DIRECTIVE = Regex("^ {0,3}::([a-z][a-z0-9_-]*)\\{.*\\}$")
    private val PENDING = Regex("^ {0,3}(?::|::|::([a-z][a-z0-9_-]*)(?:\\{[^}]*)?)$")

    /** [text] without leaked directive lines. While [streaming], a last line that may still become one is left out too. */
    fun strip(text: String, streaming: Boolean): String {
        if (!text.contains("::") && !(streaming && text.endsWith(':'))) return text
        val lines = text.split('\n')
        var fence: String? = null
        val kept = lines.filterIndexed { index, raw ->
            val line = raw.trimEnd('\r')
            val mark = FENCE.find(line)
            val open = fence
            when {
                open != null -> {
                    if (mark != null && mark.groupValues[1].startsWith(open) && mark.groupValues[2].isBlank()) fence = null
                    true
                }
                mark != null -> {
                    fence = mark.groupValues[1]
                    true
                }
                else -> keeps(line, isGrowing = streaming && index == lines.lastIndex)
            }
        }
        if (kept.size == lines.size) return text
        return kept.joinToString("\n").trimEnd().trimStart('\n', '\r')
    }

    private fun keeps(line: String, isGrowing: Boolean): Boolean {
        DIRECTIVE.find(line.trimEnd())?.let { return it.groupValues[1] == SUPPORTED }
        if (!isGrowing) return true
        val started = PENDING.find(line) ?: return true
        return started.groupValues[1] == SUPPORTED && '{' in line
    }
}
