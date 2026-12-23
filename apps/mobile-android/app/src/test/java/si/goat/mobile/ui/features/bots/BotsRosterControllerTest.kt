package si.goat.mobile.ui.features.bots

import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.features.bots.BotRosterEntry
import si.goat.mobile.core.transport.InMemoryFleetKeyValueStore
import si.goat.mobile.features.bots.tab.BotsRosterController

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class BotsRosterControllerTest {
    @Test fun pinChoicesAreScopedToMachineAndRestored() {
        val storage = InMemoryFleetKeyValueStore()
        val bots = (0..7).map { BotRosterEntry("$it", "Bot %02d".format(it), isMain = it == 0) }
        val model = BotsRosterController(storage)
        assertEquals(listOf("0", "1", "2"), model.sections("a", bots).pinned.map { it.id })
        model.unpin("a", bots, "1")
        assertEquals(listOf("0", "2"), model.sections("a", bots).pinned.map { it.id })
        assertEquals(listOf("0", "1", "2"), model.sections("b", bots).pinned.map { it.id })
        assertEquals(listOf("0", "2"), BotsRosterController(storage).sections("a", bots).pinned.map { it.id })
    }
    @Test fun aNewAnswerShowsInTheSamePlace() {
        val bots = (0..7).map { BotRosterEntry("$it", "Bot %02d".format(it), isMain = it == 0) }
        val model = BotsRosterController(InMemoryFleetKeyValueStore())
        model.sections("a", bots)
        val after = model.sections("a", bots.map { it.copy(latestAnswer = "New ${it.id}", working = true) })
        assertEquals(listOf("New 0", "New 1", "New 2"), after.pinned.map { it.latestAnswer })
        assertTrue((after.unpinned + after.visibleUnpinned).all { it.working })
    }
    @Test fun pinCapAndShowAllMatchRosterActions() {
        val bots = (0..10).map { BotRosterEntry("$it", "Bot %02d".format(it), isMain = it == 0) }
        val model = BotsRosterController(InMemoryFleetKeyValueStore())
        (3..8).forEach { model.pin("a", bots, "$it") }
        assertEquals(6, model.sections("a", bots).pinned.size)
        assertEquals(5, model.sections("a", bots, true).visibleUnpinned.size)
    }
}
