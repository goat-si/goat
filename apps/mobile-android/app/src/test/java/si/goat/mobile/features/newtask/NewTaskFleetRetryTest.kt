package si.goat.mobile.features.newtask

import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.NewTaskFleetStartResult
import si.goat.mobile.core.models.NewTaskProjectRef
import si.goat.mobile.core.models.NewTaskUploadedAttachment
import si.goat.mobile.features.threads.newtask.NewTaskDraftController
import si.goat.mobile.features.threads.newtask.NewTaskFlowStore
import si.goat.mobile.features.threads.newtask.NewTaskStartOutcome

/** Review pass 5, R5-02 and R5-04: what a fleet start sends, and its idempotency key across retries. */
class NewTaskFleetRetryTest {
    private val store = NewTaskFlowStore()
    private val image = ComposerAttachment("a1", "shot.png", AttachmentKind.IMAGE, "80 KB")
    private val log = ComposerAttachment("a2", "log.txt", AttachmentKind.FILE, "2 KB")

    private fun studio(client: FleetClient) = client.catalog.value.project(NewTaskProjectRef(FleetClient.STUDIO, "goat"))!!

    @Test
    fun anAttachmentOnlyStartGoesOutButNeverWithAnUploadMissing() = runTest(UnconfinedTestDispatcher()) {
        val client = FleetClient()
        val controller = NewTaskDraftController(client, store, this)
        val project = studio(client)
        controller.ensureLoaded("r1", project)
        store.update("r1") { it.copy(text = "   ", attachments = listOf(image)) }
        assertTrue(controller.start("r1", project) is NewTaskStartOutcome.Started)
        assertEquals("", client.fleetStarts.single().text)
        // R5-02: if any attachment did not upload, nothing is started, so none is silently dropped.
        store.update("r2") { it.copy(text = "two files", attachments = listOf(image, log)) }
        controller.ensureLoaded("r2", project)
        client.uploadResult = { CoreValueResult.Success(listOf(NewTaskUploadedAttachment("a1", "u1"))) }
        val refused = controller.start("r2", project)
        assertTrue("The person must be told why nothing started: $refused", refused is NewTaskStartOutcome.Refused)
        assertEquals(1, client.fleetStarts.size)
        assertEquals(false, store.get("r2").submitting)
    }

}
