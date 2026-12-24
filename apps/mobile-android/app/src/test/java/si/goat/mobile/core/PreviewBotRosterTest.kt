package si.goat.mobile.core

import kotlinx.coroutines.test.runTest
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.bots.BotRosterCore

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class PreviewBotRosterTest {
    @Test fun selectingAMachineChangesTheRosterTarget() = runTest {
        val client = PreviewGoatCoreClient()
        val second = client.workspace.value.hosts[1]
        client.selectBotRosterMachine(second.id)
        assertEquals(second.id, client.botRoster.value.environmentId)
    }

    @Test fun creationAvailabilityTracksTheTargetMachine() {
        val client = PreviewGoatCoreClient()
        val target = client.workspace.value.hosts[1]
        assertTrue(client.botCreationAvailability(target.id).canCreate)
        client.setPreviewWorkspace(client.workspace.value.copy(hosts = client.workspace.value.hosts.map {
            if (it.id == target.id) it.copy(isOnline = false) else it
        }))
        assertFalse(client.botCreationAvailability(target.id).canCreate)
    }

    @Test fun repeatedCreateRequestDoesNotDuplicateTheBot() = runTest {
        val client = PreviewGoatCoreClient()
        val environment = client.botRoster.value.environmentId!!
        val first = client.createBot(environment, "Helper", "", "bean", requestId = "request-1")
        val second = client.createBot(environment, "Helper", "", "bean", requestId = "request-1")
        assertEquals(first, second)
        assertEquals(1, client.botRoster.value.entries.count { it.name == "Helper" })
    }

    @Test fun creationOnAnotherMachineIsVisibleAfterSelectingIt() = runTest {
        val client = PreviewGoatCoreClient()
        val second = client.workspace.value.hosts[1]
        assertTrue(client.createBot(second.id, "Remote helper", "", "bean") is CoreValueResult.Success)
        client.selectBotRosterMachine(second.id)
        assertTrue(client.botRoster.value.entries.any { it.name == "Remote helper" })
    }

    @Test fun createsOnlyOnTheRosterMachineAndUpdatesItsRoster() = runTest {
        val client = PreviewGoatCoreClient()
        val roster = client.botRoster.value
        assertEquals(11, roster.entries.size)
        assertTrue(roster.entries.any { it.waiting })
        assertTrue(roster.entries.any { it.working })
        val rows = BotRosterCore.sections(roster.entries, null, showAll = true).visibleUnpinned
        assertTrue(rows.any { it.working })
        assertTrue(rows.any { it.waiting })
        val refused = client.createBot("wrong-machine", "Example", "", "bean")
        assertTrue(refused is CoreValueResult.Failure)
        assertEquals(11, client.botRoster.value.entries.size)
        val created = client.createBot(roster.environmentId!!, "Example", "Support", "bean")
        assertTrue(created is CoreValueResult.Success)
        assertEquals("Example", client.botRoster.value.entries.last().name)
    }
}
