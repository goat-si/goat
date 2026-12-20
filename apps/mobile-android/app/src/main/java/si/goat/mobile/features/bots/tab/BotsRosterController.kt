package si.goat.mobile.features.bots.tab

import si.goat.mobile.core.storage.BotPinnedStore
import si.goat.mobile.features.bots.BotRosterEntry
import si.goat.mobile.core.transport.FleetKeyValueStore
import si.goat.mobile.features.bots.RosterSections
import si.goat.mobile.features.bots.rosterSections

/** RN features/workspace/BotsTabScreen.tsx:511-540. */
class BotsRosterController(storage: FleetKeyValueStore) {
    private val pins = BotPinnedStore(storage)

    fun sections(computer: String, entries: List<BotRosterEntry>, showAll: Boolean = false): RosterSections =
        rosterSections(entries, pins.get(computer), showAll)

    fun pin(computer: String, entries: List<BotRosterEntry>, botId: String) {
        val sections = sections(computer, entries)
        if (!sections.canPinMore || entries.none { it.id == botId && !it.isMain }) return
        val live = entries.map { it.id }.toSet()
        val base = (pins.get(computer) ?: sections.defaultPinnedIds).filter { it in live }
        if (botId !in base) pins.set(computer, (base + botId).take(6))
    }

    fun unpin(computer: String, entries: List<BotRosterEntry>, botId: String) {
        if (entries.none { it.id == botId && !it.isMain }) return
        val sections = sections(computer, entries)
        val live = entries.map { it.id }.toSet()
        val base = (pins.get(computer) ?: sections.defaultPinnedIds).filter { it in live }
        pins.set(computer, base.filterNot { it == botId })
    }
}
