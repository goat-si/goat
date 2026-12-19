package si.goat.mobile.core

import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class FleetHubClientTest {
    @Test fun previewPromotesOnlyKnownMachines() = runBlocking {
        val client = PreviewGoatCoreClient()
        val machine = client.workspace.value.hosts.first()
        assertTrue(client.setFleetHub(machine.id) is CoreActionResult.Accepted)
        assertEquals(machine.id, client.fleetHubId.value)
        assertTrue(client.setFleetHub("missing") is CoreActionResult.Rejected)
        assertEquals(machine.id, client.fleetHubId.value)
    }
}
