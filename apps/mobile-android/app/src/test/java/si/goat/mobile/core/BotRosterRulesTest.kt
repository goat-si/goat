package si.goat.mobile.core

import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.storage.BotPinnedStore
import si.goat.mobile.features.bots.BotRosterEntry
import si.goat.mobile.core.transport.InMemoryFleetKeyValueStore
import si.goat.mobile.features.bots.botStatusLine
import si.goat.mobile.features.bots.BotRosterCore

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class BotRosterRulesTest {
    private val entries = (0..10).map { BotRosterEntry("$it", "Bot %02d".format(it), isMain = it == 0) }

    @Test fun defaultEmptyCustomAndExpandedRoster() {
        val initial = BotRosterCore.sections(entries, null, false)
        assertEquals(listOf("0", "1", "2"), initial.pinned.map { it.id })
        assertEquals(6, initial.visibleUnpinned.size)
        assertEquals(2, initial.hiddenCount)
        assertEquals(listOf("0"), BotRosterCore.sections(entries, emptyList(), false).pinned.map { it.id })
        assertEquals(10, BotRosterCore.sections(entries, emptyList(), true).visibleUnpinned.size)
        val capped = BotRosterCore.sections(entries, entries.map { it.id }, false)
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
        val reopened = BotPinnedStore(values)
        reopened.set("computer:0", listOf("new"))
        reopened.set("computer:64", listOf("last"))
        assertNull(BotPinnedStore(values).get("computer:1"))
        assertEquals(listOf("new"), BotPinnedStore(values).get("computer:0"))
    }

    @Test fun statusPrecedenceAndElapsedTime() {
        val bot = entries.first()
        assertEquals("Main assistant", botStatusLine(bot, "Mac", 0).subtitle)
        assertEquals("Needs you · Mac", botStatusLine(bot.copy(waiting = true, ownedAsks = 2), "Mac", 0).subtitle)
        assertEquals("1 item needs you", botStatusLine(bot.copy(ownedAsks = 1), "Mac", 0).subtitle)
        assertEquals("Working · Mac", botStatusLine(bot.copy(working = true), "Mac", 0).subtitle)
        assertEquals("Working 1m · Mac", botStatusLine(bot.copy(working = true, startedAtMs = 0), "Mac", 60000).subtitle)
        assertEquals("Working 1h · Mac", botStatusLine(bot.copy(working = true, startedAtMs = 0), "Mac", 3600000).subtitle)
        assertEquals("Member bot", botStatusLine(bot.copy(isMain = false), "Mac", 0).subtitle)
        assertEquals("Support", botStatusLine(bot.copy(isMain = false, purpose = " Support "), "Mac", 0).subtitle)
        assertEquals("2 items need you", botStatusLine(bot.copy(ownedAsks = 2), "Mac", 0).subtitle)
        assertEquals("Working 1h 2m · Mac", botStatusLine(bot.copy(working = true, startedAtMs = 0), "Mac", 3720000).subtitle)
        assertEquals("Finished", botStatusLine(bot.copy(latestAnswer = "Finished"), "Mac", 0).subtitle)
        assertEquals("Hello link world", botStatusLine(bot.copy(latestAnswer = "# **Hello** [link](https://example.test)\nworld"), "Mac", 0).subtitle)
        assertEquals("Main assistant", botStatusLine(bot.copy(waiting = true, sessionArchived = true), "Mac", 0).subtitle)
    }
}
