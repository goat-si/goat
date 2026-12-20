package si.goat.mobile.features.newtask
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.core.AttachmentKind
import si.goat.mobile.core.ComposerAttachment
import si.goat.mobile.core.CoreValueResult
import si.goat.mobile.core.NewTaskFleetStartResult
import si.goat.mobile.core.NewTaskProjectRef
import si.goat.mobile.core.NewTaskUploadedAttachment

/** Review pass 5, R5-04: a relayed start's idempotency key across retries (RN NewTaskDraftScreen.tsx:971-979). */
class NewTaskFleetCommandIdTest {
    private val store = NewTaskFlowStore()

    private fun studio(client: FleetClient) = client.catalog.value.project(NewTaskProjectRef(FleetClient.STUDIO, "goat"))!!

    @Test
    fun aDefiniteRefusalRotatesTheCommandIdAndAnUnknownOutcomeKeepsIt() = runTest(UnconfinedTestDispatcher()) {
        val client = FleetClient()
        val controller = NewTaskDraftController(client, store, this)
        val project = studio(client)
        controller.ensureLoaded("r1", project)
        store.update("r1") { it.copy(text = "Profile the relay") }
        client.startResults += NewTaskFleetStartResult.Refused("Attachment too large.")
        client.startResults += NewTaskFleetStartResult.UnknownOutcome("The relay did not answer.")
        controller.start("r1", project)
        controller.start("r1", project)
        controller.start("r1", project)
        val ids = client.fleetStarts.map { it.commandId }
        assertNotEquals("a refused start gets a new key", ids[0], ids[1])
        assertEquals("an unknown outcome retries with the same key", ids[1], ids[2])
        assertEquals(ids[2], store.get("r1").commandId)
    }
}
