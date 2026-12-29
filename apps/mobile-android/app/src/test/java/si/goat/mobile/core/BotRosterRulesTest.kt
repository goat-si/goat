package si.goat.mobile.core

import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.storage.BotPinnedStore
import si.goat.mobile.core.transport.InMemoryFleetKeyValueStore

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class BotRosterRulesTest {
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
}
