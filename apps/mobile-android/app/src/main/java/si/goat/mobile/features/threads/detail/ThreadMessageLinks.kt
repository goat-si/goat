package si.goat.mobile.features.threads.detail

/** A link or a file path in a message, for "Copy link" and "Copy path". */
data class ThreadMessageLink(val target: String, val isPath: Boolean)

object ThreadMessageLinks {
    private const val MAX_LINKS = 12
    private val MARKDOWN_LINK = Regex("""\[[^\]\n]*]\(<?([^)\s>]+)>?\)""")
    private val BARE_URL = Regex("""https?://[^\s<>"'`]+""")
    private val INLINE_CODE = Regex("""`([^`\n]+)`""")
    private val FILE_PATH = Regex("""^(?:~?/|\./|\.\./|[A-Za-z]:[\\/])?[\w.@+-]+(?:[\\/][\w.@+-]+)*\.[A-Za-z][A-Za-z0-9]{0,9}(?::\d+)?$""")
    private val INTERNAL = setOf("goat-context", "t3-context", "app")

    fun of(markdown: String): List<ThreadMessageLink> {
        val links = LinkedHashMap<String, ThreadMessageLink>()
        fun add(raw: String, codePath: Boolean = false) {
            val target = raw.trim().trimEnd('.', ',', ';', ':', '!', '?')
            val scheme = target.substringBefore(':', "").lowercase()
            val isUrl = target.startsWith("http://") || target.startsWith("https://") || target.startsWith("mailto:")
            if (target.isEmpty() || scheme in INTERNAL || target.startsWith("#")) return
            if (isUrl) links.putIfAbsent(target, ThreadMessageLink(target, isPath = false))
            else if (FILE_PATH.matches(target) && (!codePath || '/' in target || '\\' in target)) links.putIfAbsent(target, ThreadMessageLink(target, isPath = true))
        }
        MARKDOWN_LINK.findAll(markdown).forEach { add(it.groupValues[1]) }
        BARE_URL.findAll(MARKDOWN_LINK.replace(markdown, " ")).forEach { match -> add(match.value.trimUnbalancedParen()) }
        INLINE_CODE.findAll(markdown).forEach { add(it.groupValues[1], codePath = true) }
        return links.values.take(MAX_LINKS)
    }

    private fun String.trimUnbalancedParen(): String = if (endsWith(')') && count { it == ')' } > count { it == '(' }) dropLast(1) else this
}
