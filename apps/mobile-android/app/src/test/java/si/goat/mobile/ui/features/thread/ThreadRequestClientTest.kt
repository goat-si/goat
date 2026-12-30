package si.goat.mobile.ui.features.thread

import kotlinx.coroutines.test.runTest
import org.junit.Assert.*
import org.junit.Test
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.features.threads.ProviderApprovalDecision
import si.goat.mobile.core.rpc.UnboundGoatCoreClient

class ThreadRequestClientTest {
    @Test fun unboundClientReportsUnavailableForNewThreadOperations() = runTest {
        val client = UnboundGoatCoreClient()
        assertTrue(client.respondToApproval("t", "r", ProviderApprovalDecision.ACCEPT) is CoreActionResult.Unavailable)
        assertTrue(client.submitUserInput("t", "q", mapOf("x" to listOf("a"))) is CoreActionResult.Unavailable)
        assertTrue(client.dismissUserInput("t", "q") is CoreActionResult.Unavailable)
        assertTrue(client.loadOlderThreadHistory("t") is CoreActionResult.Unavailable)
        val (result, id) = client.forkThreadFromMessage("t", "m")
        assertTrue(result is CoreActionResult.Unavailable)
        assertNull(id)
    }
}
