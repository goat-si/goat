package si.goat.mobile.core.rpc

import org.json.JSONObject

/**
 * The name people read for a GOAT tool call (web and React Native `goatMcpToolPresentation.ts`). Providers prefix tool ids
 * in their own ways, and `goat_call` names its real tool in its arguments, so both are resolved here.
 */
internal object GoatToolNames {
    private val SERVERS = setOf("goat", "goatdirect", "goat-direct", "goat_direct", "t3-code", "t3_code", "t3code")
    private val COMPLETION_SUFFIX = Regex("""\s+(?:complete|completed)\s*$""", RegexOption.IGNORE_CASE)
    private val APPROVAL_LABEL = Regex("""^(?:Run|Running|Ran) (mcp_\S+?)\??$""")
    private val MCP_NAME = Regex("""^mcp__(.+?)__(.+)$""", RegexOption.IGNORE_CASE)
    private val NAMESPACED = Regex("""^(?:goat[-_]direct|goatdirect|goat|t3-code|t3_code|t3code)(?:[.:/]|\s*·\s*)(.+)$""", RegexOption.IGNORE_CASE)
    private val PREFIXED = Regex(
        """^(?:mcp[-_]{1,2})?(?:goat[-_]direct|goatdirect|goat|t3[-_ ]?code)(?:__|[-_.:/ ])(.+)$""", RegexOption.IGNORE_CASE,
    )
    private val THREAD_SERVER = Regex("""^(?:goat|t3-code)-""", RegexOption.IGNORE_CASE)
    private val CUT_TARGET = Regex("""^\s*\{\s*"(?:path|name|tool)"\s*:\s*"([\w.]+)"""")
    private const val MAX_NAME_CHARS = 256
    private val TARGET_KEYS = listOf("path", "name", "tool")

    /** Null for a tool that is not GOAT's: its row keeps the label it has. */
    fun displayName(toolName: String?, input: JSONObject? = null): String? {
        val id = toolId(toolName) ?: return null
        if (id == "goat_call") targetOf(input)?.let { return nameOfTarget(it) }
        return GoatToolNameTable.byId[id] ?: words(id)
    }

    /** The name of one capability path, as the calls inside a Code Mode cell carry it. */
    fun nameOfTarget(target: String): String = GoatToolNameTable.byId[target] ?: displayName(target) ?: words(target)

    /** The GOAT tool id inside a provider's tool name, or null. */
    fun toolId(rawName: String?): String? {
        val raw = rawName?.trim()?.takeIf { it.isNotEmpty() && it.length <= MAX_NAME_CHARS } ?: return null
        val trimmed = raw.replace(COMPLETION_SUFFIX, "").trim()
        val label = APPROVAL_LABEL.find(trimmed)?.groupValues?.get(1) ?: trimmed
        val known = GoatToolNameTable.byId
        if (label in known) return label
        MCP_NAME.find(label)?.let { match ->
            return match.groupValues[2].takeIf { match.groupValues[1].lowercase() in SERVERS }
        }
        NAMESPACED.find(label)?.let { return it.groupValues[1] }
        PREFIXED.find(label)?.groupValues?.get(1)?.takeIf { it in known }?.let { return it }
        // OpenCode joins its server name, goat-<thread>, to the tool with "_". A thread id can hold "_" too.
        if (!THREAD_SERVER.containsMatchIn(label)) return null
        return known.keys.filter { label.endsWith("_$it") }.maxByOrNull { it.length }
    }

    private fun targetOf(input: JSONObject?): String? {
        if (input == null) return null
        // Long arguments come as {truncated, summary}, and the summary is the start of their JSON.
        if (input.optBoolean("truncated", false)) return CUT_TARGET.find(input.optNonNullString("summary"))?.groupValues?.get(1)
        val resource = input.optNonNullString("resource").trim()
        val verb = input.optNonNullString("verb").trim()
        if (resource.isNotEmpty() && verb.isNotEmpty()) return "$resource.$verb"
        return TARGET_KEYS.firstNotNullOfOrNull { key -> input.optNonNullString(key).trim().takeIf { it.isNotEmpty() } }
    }

    /** "memory.sync_status" reads as "Memory sync status". */
    private fun words(id: String): String = id.removePrefix("goat_").split('.', '_', '-').filter { it.isNotEmpty() }
        .joinToString(" ").replaceFirstChar { it.uppercase() }.ifEmpty { id }
}
