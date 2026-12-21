package si.goat.mobile.features.newtask

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.NewTaskConnectionPhase
import si.goat.mobile.core.models.NewTaskEnvironment
import si.goat.mobile.core.models.NewTaskFleetMachine
import si.goat.mobile.core.models.NewTaskFleetStartRequest
import si.goat.mobile.core.models.NewTaskFleetStartResult
import si.goat.mobile.core.models.NewTaskFleetStatus
import si.goat.mobile.core.models.NewTaskProject
import si.goat.mobile.core.models.NewTaskProjectRef
import si.goat.mobile.core.models.NewTaskStartRequest
import si.goat.mobile.core.models.NewTaskStarted
import si.goat.mobile.core.models.NewTaskUploadedAttachment
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.features.threads.newtask.FleetSwitch
import si.goat.mobile.features.threads.newtask.NewTaskDraftController
import si.goat.mobile.features.threads.newtask.NewTaskFlowStore
import si.goat.mobile.features.threads.newtask.NewTaskStartOutcome
import si.goat.mobile.features.threads.newtask.fleetStatusLine
import si.goat.mobile.features.threads.newtask.fleetSwitch
import si.goat.mobile.features.threads.newtask.matchCarriedFleetProject
import si.goat.mobile.features.threads.newtask.noProjectStartLocation
import si.goat.mobile.features.threads.newtask.startNewTask

/**
 * A fleet machine's client: uploads and starts go through the paired host that relays it. The preview catalog has
 * "Studio 2", relayed by the Mac; this adds a machine that needs an update.
 */
internal class FleetClient(private val base: PreviewGoatCoreClient = PreviewGoatCoreClient()) : GoatCoreClient by base {
    val uploads = mutableListOf<Pair<String, List<String>>>()
    val fleetStarts = mutableListOf<NewTaskFleetStartRequest>()
    val pairedStarts = mutableListOf<NewTaskStartRequest>()
    var uploadResult: (List<ComposerAttachment>) -> CoreValueResult<List<NewTaskUploadedAttachment>> =
        { list -> CoreValueResult.Success(list.map { NewTaskUploadedAttachment(it.id, "upload/" + it.id) }) }
    val startResults = ArrayDeque<NewTaskFleetStartResult>()
    val rememberedMachines = mutableListOf<Pair<String, String>>()
    val catalog = MutableStateFlow(
        base.newTaskCatalog.value.copy(
            environments = base.newTaskCatalog.value.environments +
                NewTaskEnvironment(OLD_BOX, "Old box", NewTaskConnectionPhase.OFFLINE, fleet = NewTaskFleetMachine("host-mac-lan", NewTaskFleetStatus.UPDATE_NEEDED)),
        ),
    )
    override val newTaskCatalog: StateFlow<NewTaskCatalog> get() = catalog

    override suspend fun prepareFleetStartAttachments(transportEnvironmentId: String, requestId: String, attachments: List<ComposerAttachment>): CoreValueResult<List<NewTaskUploadedAttachment>> {
        uploads += transportEnvironmentId to attachments.map { it.id }
        return uploadResult(attachments)
    }

    override suspend fun startFleetThread(request: NewTaskFleetStartRequest): NewTaskFleetStartResult {
        fleetStarts += request
        return startResults.removeFirstOrNull() ?: NewTaskFleetStartResult.Started("fleet-thread-1")
    }

    override suspend fun startNewTask(request: NewTaskStartRequest): CoreValueResult<NewTaskStarted> {
        pairedStarts += request
        return base.startNewTask(request)
    }

    override suspend fun rememberNewTaskExecutionMachine(hostEnvironmentId: String, machineEnvironmentId: String): si.goat.mobile.core.auth.CoreActionResult {
        rememberedMachines += hostEnvironmentId to machineEnvironmentId
        return si.goat.mobile.core.auth.CoreActionResult.Accepted
    }

    companion object {
        const val STUDIO = "fleet:host-mac-lan:studio2"
        const val OLD_BOX = "fleet:host-mac-lan:oldbox"
    }
}

/** Review pass 5: New thread on a fleet machine (RN NewTaskDraftScreen.tsx:938-989, use-new-task-fleet.ts:194-220). */
class NewTaskFleetStartTest {
    private val store = NewTaskFlowStore()
    private val file = ComposerAttachment("a1", "log.txt", AttachmentKind.FILE, "2 KB")

    private fun studioProject(client: FleetClient) = client.catalog.value.project(NewTaskProjectRef(FleetClient.STUDIO, "goat"))!!

    @Test
    fun fleetMachinesArePickableOnlineOrConnectingAndCarryTheProjectByItsRepository() {
        assertTrue(NewTaskFleetStatus.ONLINE.selectable && NewTaskFleetStatus.CONNECTING.selectable)
        assertEquals(false, NewTaskFleetStatus.UPDATE_NEEDED.selectable)
        val client = FleetClient()
        val catalog = client.catalog.value
        val goatMac = catalog.project(NewTaskProjectRef("host-mac-lan", "goat"))!!
        assertEquals(FleetSwitch.Switched(studioProject(client)), fleetSwitch(catalog, goatMac, FleetClient.STUDIO))
        val docs = catalog.project(NewTaskProjectRef("host-mac-lan", "docs-site"))!!
        assertEquals(FleetSwitch.ChooseProject, fleetSwitch(catalog, docs, FleetClient.STUDIO))
        assertEquals(FleetSwitch.Switched(noProjectStartLocation(FleetClient.STUDIO)), fleetSwitch(catalog, noProjectStartLocation("host-mac-lan"), FleetClient.STUDIO))
        assertEquals("Needs a GOAT 2 update · via Mac Studio (Office)", fleetStatusLine(catalog, catalog.environment(FleetClient.OLD_BOX)!!))
    }

    @Test
    fun aCarriedProjectNeedsOneMatchNeverAGuess() {
        val selected = NewTaskProject("mac", "goat", "goat", "/Users/a/goat", repositoryKey = "github.com/x/goat")
        val two = listOf(
            NewTaskProject("f", "g1", "goat", "/srv/one", repositoryKey = "github.com/x/goat"),
            NewTaskProject("f", "g2", "goat", "/srv/goat", repositoryKey = "github.com/x/goat"),
        )
        assertEquals("g2", matchCarriedFleetProject(two, selected)?.id)
        assertNull(matchCarriedFleetProject(two.map { it.copy(workspaceRoot = "/srv/other") }, selected))
        val folderOnly = listOf(NewTaskProject("f", "g3", "Goat", "/home/goat"))
        assertEquals("g3", matchCarriedFleetProject(folderOnly, selected.copy(repositoryKey = null))?.id)
    }

    @Test
    fun aFleetStartUploadsTheAttachmentsToTheRelayFirstThenStartsThere() = runTest(UnconfinedTestDispatcher()) {
        val client = FleetClient()
        val controller = NewTaskDraftController(client, store, this)
        val project = studioProject(client)
        controller.ensureLoaded("r1", project)
        store.update("r1") { it.copy(text = "Profile the relay", attachments = listOf(file)) }
        val outcome = controller.start("r1", project)
        assertEquals(listOf("host-mac-lan" to listOf("a1")), client.uploads)
        val request = client.fleetStarts.single()
        assertEquals("host-mac-lan", request.transportEnvironmentId)
        assertEquals(FleetClient.STUDIO, request.machineEnvironmentId)
        assertEquals(listOf(NewTaskUploadedAttachment("a1", "upload/a1")), request.uploadedAttachments)
        assertEquals(NewTaskStartOutcome.Started(GoatThreadRef("host-mac-lan", "fleet-thread-1")), outcome)
        assertTrue(client.pairedStarts.isEmpty())
        // R5-01: the machine is remembered for the next New thread (RN NewTaskDraftScreen.tsx:980).
        assertEquals(listOf("host-mac-lan" to FleetClient.STUDIO), client.rememberedMachines)
    }

    @Test
    fun aFailedUploadOrStartSaysWhichMachineAndKeepsTheDraft() = runTest(UnconfinedTestDispatcher()) {
        val client = FleetClient().apply { uploadResult = { CoreValueResult.Failure("Disk full on the relay.") } }
        val controller = NewTaskDraftController(client, store, this)
        val project = studioProject(client)
        controller.ensureLoaded("r1", project)
        store.update("r1") { it.copy(text = "Profile the relay", attachments = listOf(file)) }
        assertEquals(NewTaskStartOutcome.Refused("Could not start the thread on Studio 2", "Disk full on the relay."), controller.start("r1", project))
        assertTrue(client.fleetStarts.isEmpty())
        client.uploadResult = { list -> CoreValueResult.Success(list.map { NewTaskUploadedAttachment(it.id, "u") }) }
        client.startResults += NewTaskFleetStartResult.Refused("  ")
        assertEquals(NewTaskStartOutcome.Refused("Could not start the thread on Studio 2", "Studio 2 did not answer. Try again."), controller.start("r1", project))
        assertEquals("Profile the relay", store.get("r1").text)
        assertEquals(listOf(file), store.get("r1").attachments)
        assertEquals(false, store.get("r1").submitting)
    }

    @Test
    fun previewFleetStartIncludesTheFirstMessageInTheCreatedThread() = runTest(UnconfinedTestDispatcher()) {
        val preview = PreviewGoatCoreClient()
        val localStore = NewTaskFlowStore()
        val controller = NewTaskDraftController(preview, localStore, this)
        val project = preview.newTaskCatalog.value.project(NewTaskProjectRef(FleetClient.STUDIO, "goat"))!!
        controller.ensureLoaded("r-fleet", project)
        controller.setText("r-fleet", "Ship the first fleet message")

        val outcome = controller.start("r-fleet", project) as NewTaskStartOutcome.Started
        val detail = preview.observeThread(outcome.thread.threadId).value
        assertTrue(
            "Expected preview fleet thread to include first message, got ${detail?.items}",
            detail?.items?.any { it.body.contains("Ship the first fleet message") } == true,
        )
    }
}
