package si.goat.mobile.features.bots.tab

import si.goat.mobile.core.storage.BotPinnedStore
import si.goat.mobile.features.bots.BotRosterCore
import si.goat.mobile.features.bots.BotRosterEntry
import si.goat.mobile.core.transport.FleetKeyValueStore
import si.goat.mobile.features.bots.RosterSections

/** The pins of each computer on this phone, and the sections the shared core makes of them. */
class BotsRosterController(storage: FleetKeyValueStore) {
    private val pins = BotPinnedStore(storage)

    /** The last layout. The screen asks again for every new status or face, and those move no bot. */
    private var latest: Pair<List<Any?>, RosterSections>? = null

    fun sections(computer: String, entries: List<BotRosterEntry>, showAll: Boolean = false): RosterSections {
        val pinned = pins.get(computer)
        val asked = listOf(entries.map { listOf(it.id, it.name, it.isMain, it.hidden, it.lastActivityAtMs) }, pinned, showAll)
        return latest?.takeIf { it.first == asked }?.second?.showing(entries) ?: BotRosterCore.sections(entries, pinned, showAll).also { latest = asked to it }
    }

    fun pin(computer: String, entries: List<BotRosterEntry>, botId: String) = change(computer, entries, botId, pinned = true)

    fun unpin(computer: String, entries: List<BotRosterEntry>, botId: String) = change(computer, entries, botId, pinned = false)

    private fun change(computer: String, entries: List<BotRosterEntry>, botId: String, pinned: Boolean) {
        BotRosterCore.changePin(entries, pins.get(computer), botId, pinned)?.let { pins.set(computer, it) }
    }
}
