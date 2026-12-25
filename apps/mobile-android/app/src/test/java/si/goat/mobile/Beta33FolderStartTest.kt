package si.goat.mobile

import android.content.Context
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.models.NewTaskFleetStartRequest
import si.goat.mobile.core.models.NewTaskFleetStartResult
import si.goat.mobile.core.models.NewTaskProject
import si.goat.mobile.core.models.NewTaskStartRequest
import si.goat.mobile.core.models.NewTaskWorkspaceMode
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.newtask.NewTaskDraftState
import si.goat.mobile.features.threads.newtask.NewTaskSentStart
import si.goat.mobile.features.threads.newtask.NewTaskStartJournal
import si.goat.mobile.features.threads.newtask.SharedPreferencesNewTaskDraftPersistence
import si.goat.mobile.features.threads.newtask.folderStartLocation
import si.goat.mobile.features.threads.newtask.noProjectStartLocation

/** Android .33 lane L7: what `start_thread` gets for No project and Folder path ("no project goat2-folder:~/developer/..."). */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta33FolderStartTest {
    private val mainDispatcher = UnconfinedTestDispatcher()

    /** The host's answer to `browse_directory`, by the path it was asked for. */
    private var browse: (String) -> Pair<Boolean, String> = { path ->
        val folder = path.trimEnd('/').replaceFirst("~", "/Users/jun").ifEmpty { "/" }
        true to JSONObject().put("directoryBrowse", JSONObject().put("parentPath", folder).put("entries", JSONArray())).toString()
    }
    private val bridge = FakeNativeClientBridge().apply {
        rpcResponder = { rpc ->
            when (rpc.method) {
                "browse_directory" -> browse(JSONObject(rpc.paramsJson).getString("partialPath"))
                "start_thread" -> true to """{"threadId":"thr-new"}"""
                else -> true to "{}"
            }
        }
    }

    @Before
    fun setUp() = Dispatchers.setMain(mainDispatcher)

    @After
    fun tearDown() = Dispatchers.resetMain()

    private fun client(): LiveGoatCoreClient {
        val client = LiveGoatCoreClient(penChannel = PenChannel.DEV, bridge = bridge, ioDispatcher = mainDispatcher)
        bridge.emitChange(
            NativeClientChange(
                revision = 1L, kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = ENV,
                socketId = SOCKET, attachmentEpoch = 1L, connected = true,
            ),
        )
        bridge.emitInboundFrame(ENV, SOCKET, JSONObject().put("type", "phone_hello").put("environmentId", ENV).put("label", "Studio").toString())
        return client
    }

    private fun request(project: NewTaskProject) = NewTaskStartRequest(
        requestId = "req-1", environmentId = ENV, projectId = project.id, workspaceRoot = project.workspaceRoot,
        workspaceMode = NewTaskWorkspaceMode.LOCAL, branch = null, worktreePath = null, startFromOrigin = false,
        selection = ComposerSelection(modelId = "", modelLabel = ""), text = "Fix it", attachments = emptyList(),
    )

    private fun fleetRequest(project: NewTaskProject) = NewTaskFleetStartRequest(
        transportEnvironmentId = ENV, machineEnvironmentId = "studio-2", projectId = project.id, workspaceRoot = project.workspaceRoot,
        workspaceMode = NewTaskWorkspaceMode.LOCAL, branch = null, worktreePath = null, startFromOrigin = false,
        selection = ComposerSelection(), text = "Fix it", uploadedAttachments = emptyList(), commandId = "cmd-1",
    )

    private fun sent(method: String) = bridge.sentRpcs.filter { it.method == method }.map { JSONObject(it.paramsJson) }

    @Test
    fun aTypedHomeFolderStartsInTheFolderTheHostNames() = runTest(mainDispatcher) {
        val result = client().startNewTask(request(folderStartLocation(ENV, "~/developer/new/700_projects/cli-jaw")))
        assertTrue("start: $result", result is CoreValueResult.Success)
        assertEquals(listOf("~/developer/new/700_projects/cli-jaw/"), sent("browse_directory").map { it.getString("partialPath") })
        val start = sent("start_thread").single()
        assertFalse("projectId: ${start.opt("projectId")}", start.has("projectId"))
        assertEquals("/Users/jun/developer/new/700_projects/cli-jaw", start.getString("cwd"))
    }

    @Test
    fun anAbsoluteFolderIsSentAsItIs() = runTest(mainDispatcher) {
        for (path in listOf("/Users/jun/Developer/cli-jaw", "/", "C:\\work\\app")) {
            client().startNewTask(request(folderStartLocation(ENV, path)))
            val start = sent("start_thread").last()
            assertFalse(path, start.has("projectId"))
            assertEquals(path, start.getString("cwd"))
        }
        assertEquals(0, sent("browse_directory").size)
    }

    @Test
    fun noProjectNamesNeitherAProjectNorAFolder() = runTest(mainDispatcher) {
        client().startNewTask(request(noProjectStartLocation(ENV)))
        val start = sent("start_thread").single()
        assertFalse(start.has("projectId"))
        assertFalse(start.has("cwd"))
        assertEquals(0, sent("browse_directory").size)
    }

    @Test
    fun aProjectKeepsItsIdAndFolder() = runTest(mainDispatcher) {
        client().startNewTask(request(NewTaskProject(ENV, "proj-goat", "goat", "/work/goat")))
        val start = sent("start_thread").single()
        assertEquals("proj-goat" to "/work/goat", start.getString("projectId") to start.getString("cwd"))
    }

    @Test
    fun aFolderThatIsGoneStartsNothing() = runTest(mainDispatcher) {
        browse = { false to """{"code":"not_found","message":"The folder does not exist."}""" }
        val result = client().startNewTask(request(folderStartLocation(ENV, "~/gone")))
        assertTrue("$result", result is CoreValueResult.Failure && "~/gone" in result.message && !result.isUnavailable)
        assertEquals(0, sent("start_thread").size)
    }

    @Test
    fun anAnswerWithoutAFullPathStartsNothing() = runTest(mainDispatcher) {
        browse = { true to "{}" }
        assertTrue(client().startNewTask(request(folderStartLocation(ENV, "~/app"))) is CoreValueResult.Failure)
        assertEquals(0, sent("start_thread").size)
    }

    @Test
    fun aRelayedMachineGetsTheFolderAndNoSyntheticProject() = runTest(mainDispatcher) {
        val live = client()
        assertTrue(live.startFleetThread(fleetRequest(folderStartLocation("studio-2", "/srv/app"))) is NewTaskFleetStartResult.Started)
        assertTrue(live.startFleetThread(fleetRequest(noProjectStartLocation("studio-2"))) is NewTaskFleetStartResult.Started)
        val (folder, none) = sent("start_thread")
        assertEquals("/srv/app", folder.getString("cwd"))
        assertFalse(none.has("cwd"))
        assertTrue(listOf(folder, none).none { it.has("projectId") })
    }

    /** A phone may not browse a relayed machine, and the relaying host's home is another folder. */
    @Test
    fun aHomeFolderOfARelayedMachineIsRefusedAndNeverLookedUpElsewhere() = runTest(mainDispatcher) {
        val result = client().startFleetThread(fleetRequest(folderStartLocation("studio-2", "~/app")))
        assertTrue("$result", result is NewTaskFleetStartResult.Refused)
        assertEquals(0, sent("browse_directory").size + sent("start_thread").size)
    }

    @Test
    fun aSavedStartOfAnEarlierVersionIsBuiltAgain() = runTest(mainDispatcher) {
        val project = folderStartLocation(ENV, "~/app")
        val old = JSONObject().put("kind", "user").put("projectId", project.id).put("cwd", "~/app").put("text", "Fix it").toString()
        withContext(NewTaskStartJournal(old) {}) { client().startNewTask(request(project)) }
        val start = sent("start_thread").single()
        assertFalse(start.has("projectId"))
        assertEquals("/Users/jun/app", start.getString("cwd"))
    }

    /** No host ever started one, so it neither waits for an answer nor shares the key of the refused request. */
    @Test
    fun aDraftSavedWithSuchAStartIsAFreshOneAfterTheUpdate() {
        val prefs = ApplicationProvider.getApplicationContext<Context>().getSharedPreferences("b33-l7", Context.MODE_PRIVATE)
        val project = folderStartLocation(ENV, "~/app")
        fun reload(params: String): NewTaskDraftState {
            val draft = NewTaskDraftState(requestId = "draft-1", project = project.ref, text = "Fix it", sent = NewTaskSentStart(1L, params))
            SharedPreferencesNewTaskDraftPersistence(prefs).save(draft, 1L)
            return SharedPreferencesNewTaskDraftPersistence(prefs).load().single().first
        }
        val old = reload(JSONObject().put("projectId", project.id).put("cwd", "~/app").toString())
        assertNull(old.sent)
        assertNotEquals("draft-1", old.startKey)
        assertEquals("Fix it", old.text)
        val current = reload(JSONObject().put("cwd", "/Users/jun/app").toString())
        assertEquals("draft-1", current.startKey)
        assertEquals(1L, current.sent?.atMs)
    }

    /** A queued message replays its saved request. Everything but the folder stays as it was sent. */
    @Test
    fun aSavedHomeFolderIsCorrectedWhenTheQueueDelivers() = runTest(mainDispatcher) {
        val live = client()
        suspend fun replay(cwd: String): JSONObject {
            val saved = JSONObject().put("kind", "user").put("projectId", "goat2-folder:$cwd").put("cwd", cwd).put("text", "as sent").put("contextRecords", JSONArray().put("kept"))
            val sentAs = ArrayList<String>()
            withContext(NewTaskStartJournal(saved.toString()) { sentAs += it }) { live.startNewTask(request(noProjectStartLocation(ENV))) }
            return sent("start_thread").last().also { assertEquals("the journal keeps what went out", it.toString(), JSONObject(sentAs.single()).toString()) }
        }
        val home = replay("~")
        assertFalse(home.has("projectId") || home.has("cwd"))
        assertEquals("as sent", home.getString("text"))
        assertEquals(1, home.getJSONArray("contextRecords").length())
        assertEquals("/Users/jun/app", replay("~/app").getString("cwd"))
        val onlyHome = JSONObject().put("kind", "user").put("cwd", "~").put("text", "as sent").toString()
        withContext(NewTaskStartJournal(onlyHome) {}) { live.startNewTask(request(noProjectStartLocation(ENV))) }
        assertFalse(sent("start_thread").last().has("cwd"))
    }

    private companion object {
        const val ENV = "env-studio"
        const val SOCKET = "sock-studio"
    }
}
