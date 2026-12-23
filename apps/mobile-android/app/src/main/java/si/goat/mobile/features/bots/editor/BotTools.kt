package si.goat.mobile.features.bots.editor

import org.json.JSONArray
import org.json.JSONObject

/** Which MCP servers or skills a bot may use: all of them, only [names], or, with [except], all but [names]. */
internal data class BotToolList(val all: Boolean = true, val except: Boolean = false, val names: List<String> = emptyList()) {
    private val allowsAll: Boolean get() = all || (except && names.isEmpty())

    private fun allows(spellings: List<String>): Boolean =
        all || if (except) spellings.none { it in names } else spellings.any { it in names }

    /** Whether this list takes away something [before] allowed (crates/goat2-contracts/src/bot.rs BotToolAllowlist::narrows). */
    fun narrows(before: BotToolList, areSkills: Boolean): Boolean = when {
        allowsAll -> false
        before.allowsAll || (before.except && !except) -> true
        else -> (before.names + names).any { name ->
            // A GOAT skill answers to its own name and to "goat:name", a skill of the workspace only to its own.
            val base = if (areSkills) name.removePrefix(GOAT_SKILL_PREFIX) else name
            val spellings = if (areSkills) listOf(listOf(base, GOAT_SKILL_PREFIX + base), listOf(base)) else listOf(listOf(base))
            spellings.any { before.allows(it) && !allows(it) }
        }
    }

    fun isSameAs(other: BotToolList): Boolean =
        all == other.all && (all || (except == other.except && names.toSet() == other.names.toSet()))

    fun toJson(): Any = when {
        all -> ALL
        except -> JSONObject().put("except", JSONArray(names))
        else -> JSONArray(names)
    }

    companion object {
        private const val ALL = "all"
        private const val GOAT_SKILL_PREFIX = "goat:"

        /** The computer leaves the field out for a bot without limits. */
        fun of(raw: Any?): BotToolList = when (raw) {
            is JSONArray -> BotToolList(all = false, names = raw.names())
            is JSONObject -> BotToolList(all = false, except = true, names = raw.optJSONArray("except")?.names().orEmpty())
            else -> BotToolList()
        }

        private fun JSONArray.names(): List<String> = (0 until length()).map { optString(it) }.filter { it.isNotBlank() }

        /** One name per line, each once (apps/web/src/settings/bot/ToolsCard.tsx toolNames). */
        fun namesIn(text: String): List<String> = text.split('\n').map { it.trim() }.filter { it.isNotEmpty() }.distinct()
    }
}

/** BotProfile.tools. The computer takes both lists at once, so an edit of one sends the other as it was. */
internal data class BotTools(val mcpServers: BotToolList = BotToolList(), val skills: BotToolList = BotToolList()) {
    val isTooMany: Boolean get() = listOf(mcpServers, skills).any { !it.all && it.names.size > MAX_NAMES }
    val isTooLong: Boolean get() = listOf(mcpServers, skills).any { list -> !list.all && list.names.any { it.codePointCount(0, it.length) > MAX_NAME_LENGTH } }
    val isValid: Boolean get() = !isTooMany && !isTooLong

    fun narrows(before: BotTools): Boolean =
        mcpServers.narrows(before.mcpServers, areSkills = false) || skills.narrows(before.skills, areSkills = true)

    fun isSameAs(other: BotTools): Boolean = mcpServers.isSameAs(other.mcpServers) && skills.isSameAs(other.skills)

    fun toJson(): JSONObject = JSONObject().put("mcpServers", mcpServers.toJson()).put("skills", skills.toJson())

    companion object {
        /** The host checks the same limits (goat2-host-core bot/tools.rs MAX_NAMES). */
        const val MAX_NAMES = 256
        const val MAX_NAME_LENGTH = 256

        fun of(raw: JSONObject?): BotTools = BotTools(BotToolList.of(raw?.opt("mcpServers")), BotToolList.of(raw?.opt("skills")))
    }
}
