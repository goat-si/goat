package si.goat.mobile.core

import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner

@RunWith(RobolectricTestRunner::class)
class BotRosterRulesTest {
    private val entries = (0..10).map { BotRosterEntry("$it", "Bot $it", isMain = it == 0) }

    @Test fun defaultEmptyCustomAndExpandedRoster() {
        val initial = rosterSections(entries, null, false)
        assertEquals(listOf("0", "1", "2"), initial.pinned.map { it.id })
        assertEquals(6, initial.visibleUnpinned.size)
        assertEquals(2, initial.hiddenCount)
        assertEquals(listOf("0"), rosterSections(entries, emptyList(), false).pinned.map { it.id })
        assertEquals(10, rosterSections(entries, emptyList(), true).visibleUnpinned.size)
        val capped = rosterSections(entries, entries.map { it.id }, false)
        assertEquals(6, capped.pinned.size)
        assertFalse(capped.canPinMore)
    }

    @Test fun choicesSurviveRestartAndEvictOldestComputer() {
        val values = InMemoryFleetKeyValueStore()
        val store = BotPinnedStore(values)
        assertNull(store.get("machine"))
        store.set("machine", emptyList())
        assertEquals(emptyList<String>(), BotPinnedStore(values).get("machine"))
        repeat(64) { store.set("computer:$it", listOf("bot:$it")) }
        assertNull(BotPinnedStore(values).get("machine"))
        assertEquals(listOf("bot:63"), BotPinnedStore(values).get("computer:63"))
    }

    @Test fun statusPrecedenceAndElapsedTime() {
        val bot = entries.first()
        assertEquals("Main assistant", botStatusLine(bot, "Mac", 0).subtitle)
        assertEquals("Needs you · Mac", botStatusLine(bot.copy(waiting = true, ownedAsks = 2), "Mac", 0).subtitle)
        assertEquals("2 items need you", botStatusLine(bot.copy(ownedAsks = 2), "Mac", 0).subtitle)
        assertEquals("Working 1h 2m · Mac", botStatusLine(bot.copy(working = true, startedAtMs = 0), "Mac", 3720000).subtitle)
        assertEquals("Finished", botStatusLine(bot.copy(latestAnswer = "Finished"), "Mac", 0).subtitle)
    }
}
