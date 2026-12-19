package si.goat.mobile.core

import kotlinx.coroutines.test.runTest
import org.junit.Assert.*
import org.junit.Test

class PreviewBotRosterTest {
    @Test fun createsOnlyOnTheRosterMachineAndUpdatesItsRoster() = runTest {
        val client = PreviewGoatCoreClient()
        val roster = client.botRoster.value
        assertEquals(11, roster.entries.size)
        assertTrue(roster.entries.any { it.waiting })
        assertTrue(roster.entries.any { it.working })
        val refused = client.createBot("wrong-machine", "Example", "", "bean")
        assertTrue(refused is CoreValueResult.Failure)
        assertEquals(11, client.botRoster.value.entries.size)
        val created = client.createBot(roster.environmentId!!, "Example", "Support", "bean")
        assertTrue(created is CoreValueResult.Success)
        assertEquals("Example", client.botRoster.value.entries.last().name)
    }
}
