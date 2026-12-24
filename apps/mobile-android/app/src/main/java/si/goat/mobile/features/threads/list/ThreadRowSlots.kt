package si.goat.mobile.features.threads.list

import androidx.compose.runtime.Immutable
import androidx.compose.runtime.staticCompositionLocalOf
import org.json.JSONArray
import org.json.JSONObject

/**
 * Where the computer's layout puts the parts of a thread row (`layout.sidebarRowSlots`, iOS ThreadRowSlots.swift). [lines] are drawn
 * top to bottom, and the title is always in one of them. A status is no part: it always ends the first line, because a person
 * has to see that a thread waits for them.
 */
@Immutable
internal data class ThreadRowSlots(val lines: List<Line>) {
    enum class Item(val wireName: String) {
        PROJECT_ICON("projectIcon"),
        PROJECT_NAME("projectName"),
        TITLE("title"),
        ENVIRONMENT("environment"),
        PULL_REQUEST("pullRequest"),
        AGENTS("agents"),
        TIME("time"),
        SPACER("spacer"),
    }

    /** [wraps] is `title:wrap`: the title may take two lines. */
    data class Part(val item: Item, val wraps: Boolean = false)

    /** [keepsHeight] is `keep`: the line keeps its height when none of its parts has something to show. */
    data class Line(val parts: List<Part>, val keepsHeight: Boolean = false)

    fun draws(item: Item): Boolean = lines.any { line -> line.parts.any { it.item == item } }

    companion object {
        /** Today's lines, for an arrangement that only hides. */
        private val STOCK = listOf(
            listOf(Item.AGENTS, Item.TITLE, Item.SPACER, Item.TIME),
            listOf(Item.PROJECT_ICON, Item.PROJECT_NAME, Item.SPACER, Item.PULL_REQUEST, Item.ENVIRONMENT),
            emptyList(),
        )
        private val NAMES = listOf("top", "middle", "bottom")
        private const val MAX_SPACERS = 6
        private const val MAX_ENTRIES = 64

        /**
         * Null when there is no arrangement a phone can draw, and the row is today's. Items of the desktop row are skipped, and an
         * item no line names is not drawn, as on the web.
         */
        fun from(value: Any?): ThreadRowSlots? {
            if (value !is JSONObject) return null
            val hidden = entries(value, "hidden").mapNotNull(::part).map(Part::item).toSet() - setOf(Item.TITLE, Item.SPACER)
            val kept = entries(value, "keep").toSet()
            val placed = hidden.toMutableSet()
            var spacers = 0
            var lines = NAMES.map { name ->
                entries(value, name).mapNotNull(::part).filter { part ->
                    if (part.item == Item.SPACER) ++spacers <= MAX_SPACERS else placed.add(part.item)
                }
            }
            if (lines.flatten().none { it.item != Item.SPACER }) {
                if (hidden.isEmpty()) return null
                lines = STOCK.map { line -> line.filter { it !in hidden }.map(::Part) }
            } else if (Item.TITLE !in placed) {
                lines = listOf(lines[0], listOf(Part(Item.TITLE)) + lines[1], lines[2])
            }
            return ThreadRowSlots(
                NAMES.zip(lines) { name, parts -> Line(parts, keepsHeight = name != "top" && name in kept) }
                    .filter { line -> line.keepsHeight || line.parts.any { it.item != Item.SPACER } },
            )
        }

        private fun entries(value: JSONObject, key: String): List<String> {
            val array = value.optJSONArray(key) ?: return emptyList()
            return (0 until minOf(array.length(), MAX_ENTRIES)).mapNotNull { array.opt(it) as? String }
        }

        private fun part(entry: String): Part? {
            val item = Item.entries.firstOrNull { it.wireName == entry.substringBefore(':') } ?: return null
            return Part(item, wraps = item == Item.TITLE && entry.substringAfter(':', "") == "wrap")
        }
    }
}

/** The arrangement of the computer the app follows, null for today's rows. */
internal val LocalThreadRowSlots = staticCompositionLocalOf<ThreadRowSlots?> { null }
