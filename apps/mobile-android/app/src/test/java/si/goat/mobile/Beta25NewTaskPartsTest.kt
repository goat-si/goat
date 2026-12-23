package si.goat.mobile

import android.content.Context
import android.net.Uri
import androidx.test.core.app.ApplicationProvider
import java.util.concurrent.CountDownLatch
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.setMain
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
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.NewTaskConnectionPhase
import si.goat.mobile.core.models.NewTaskEnvironment
import si.goat.mobile.core.models.NewTaskFleetMachine
import si.goat.mobile.core.models.NewTaskFleetStatus
import si.goat.mobile.core.models.NewTaskModelCatalog
import si.goat.mobile.core.models.NewTaskProject
import si.goat.mobile.core.models.NewTaskWorkspaceMode
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerModelBlock
import si.goat.mobile.features.threads.ComposerModelDetails
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerOptionValue
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.detail.ModelPickerState
import si.goat.mobile.features.threads.newtask.BranchSearch
import si.goat.mobile.features.threads.newtask.NewProjectPublisher
import si.goat.mobile.features.threads.newtask.NewProjectState
import si.goat.mobile.features.threads.newtask.NewTaskDraftController
import si.goat.mobile.features.threads.newtask.NewTaskFlowStore
import si.goat.mobile.features.threads.newtask.NewTaskLoad
import si.goat.mobile.features.threads.newtask.NewTaskQueuedStart
import si.goat.mobile.features.threads.newtask.QueuedDelivery
import si.goat.mobile.features.threads.newtask.chooseSpeedMode
import si.goat.mobile.features.threads.newtask.newBranchName
import si.goat.mobile.features.threads.newtask.newTaskSendGate
import si.goat.mobile.features.threads.newtask.optionIn
import si.goat.mobile.features.threads.newtask.pastedImageAttachments
import si.goat.mobile.features.threads.newtask.readyDefaultSelection
import si.goat.mobile.features.threads.newtask.resolveLinkedModel
import si.goat.mobile.preview.PreviewGoatCoreClient

/** Android Beta .25 lane A1: the parts the lane adds. [Beta25NewTaskTest] has what leaves the phone. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta25NewTaskPartsTest {
    private val scope = CoroutineScope(SupervisorJob() + UnconfinedTestDispatcher())

    @Before
    fun setUp() = Dispatchers.setMain(UnconfinedTestDispatcher())

    @After
    fun tearDown() {
        scope.cancel()
        Dispatchers.resetMain()
    }

    private fun option(id: String, provider: String, account: String, blocked: Boolean = false) = ComposerModelOption(
        id, id, provider, emptyList(), emptyList(), providerInstanceId = account, isUnavailable = blocked,
        details = ComposerModelDetails(block = ComposerModelBlock.SIGNED_OUT.takeIf { blocked }),
    )

    // ---- Models ----

    @Test
    fun aModelBelongsToItsAccount() {
        val work = option("opus", "Claude", "claude-work", blocked = true)
        val home = option("opus", "Claude", "claude-home")
        val both = listOf(work, home)
        assertEquals("a signed-out account is not swapped for another", work, ComposerSelection("opus", providerInstanceId = "claude-work").optionIn(both))
        assertEquals("no account was named", home, ComposerSelection("opus").optionIn(both))
        assertNull("the account was turned off", ComposerSelection("opus", providerInstanceId = "claude-work").optionIn(listOf(home)))
        assertNull("a longer name is another account", ComposerSelection("opus", providerInstanceId = "claude").optionIn(listOf(home)))
        assertEquals("claude-home", readyDefaultSelection(both, ComposerSelection("opus", providerInstanceId = "claude-work"))?.providerInstanceId)
        assertNull(readyDefaultSelection(listOf(work)))
    }

    @Test
    fun aPromptLinkDoesNotChooseASignedOutProvider() {
        val models = listOf(option("opus", "Claude", "claude", blocked = true), option("astra", "Codex", "codex"))
        assertNull(resolveLinkedModel(models, "Claude", "opus").selection)
        assertFalse(resolveLinkedModel(models, "Claude", "opus").exact)
        assertEquals("codex", resolveLinkedModel(models, "Codex", null).selection?.providerInstanceId)
    }

    @Test
    fun aChosenSpeedReplacesTheProjectsTier() {
        val open = ModelPickerState.open(ComposerSelection("m", optionSelections = mapOf("serviceTier" to ComposerOptionValue.Text("fast"), "thinking" to ComposerOptionValue.Flag(false))))
        val chosen = open.chooseSpeedMode("Standard").draft
        assertEquals("Standard", chosen.mode)
        assertEquals(setOf("fastMode", "thinking"), chosen.optionSelections.keys)
    }

    // ---- A queued task whose provider signed out ----

    private class QueueClient(val models: List<ComposerModelOption>) : GoatCoreClient by PreviewGoatCoreClient() {
        override val newTaskCatalog = MutableStateFlow(CATALOG)
        var starts = 0
        override suspend fun loadNewTaskModels(environmentId: String, projectId: String) = CoreValueResult.Success(NewTaskModelCatalog(models, null))
        override suspend fun startNewTask(request: si.goat.mobile.core.models.NewTaskStartRequest): CoreValueResult<si.goat.mobile.core.models.NewTaskStarted> {
            starts++
            return CoreValueResult.Success(si.goat.mobile.core.models.NewTaskStarted(HUB, "thr"))
        }
    }

    @Test
    fun aQueuedTaskGoesBackToTheDraftWhenItsProviderSignedOut() = runBlocking {
        val client = QueueClient(listOf(option("opus", "Claude", "claude", blocked = true), option("astra", "Codex", "codex")))
        val store = NewTaskFlowStore()
        store.update("q") {
            it.copy(
                project = PROJECT.ref, text = "go", selection = ComposerSelection("opus", providerInstanceId = "claude"), selectedBranch = "main",
                queued = NewTaskQueuedStart(1L, "opus"),
            )
        }
        assertEquals(QueuedDelivery.FINISHED, NewTaskDraftController(client, store, scope).deliverQueued("q"))
        assertEquals(0, client.starts)
        assertNull(store.get("q").queued)
        assertEquals("Sign in to Claude on the computer, or choose another model.", store.get("q").deliveryError)
        assertEquals("opus", store.get("q").selection?.modelId)
    }

    @Test
    fun aQueuedTaskIsNotStartedOnAnotherAccountOrModel() = runBlocking {
        val client = QueueClient(listOf(option("astra", "Codex", "codex"), option("opus", "Claude", "claude-home")))
        val store = NewTaskFlowStore()
        store.update("q") {
            it.copy(
                project = PROJECT.ref, text = "go", selection = ComposerSelection("opus", providerInstanceId = "claude-work"), selectedBranch = "main",
                queued = NewTaskQueuedStart(1L, "opus"),
            )
        }
        assertEquals(QueuedDelivery.FINISHED, NewTaskDraftController(client, store, scope).deliverQueued("q"))
        assertEquals("the work account was turned off", 0, client.starts)
        assertTrue(store.get("q").deliveryError.orEmpty().startsWith("The chosen model is no longer available."))
        assertEquals("the draft would send another model", "claude-work", store.get("q").selection?.providerInstanceId)
        assertFalse(newTaskSendGate(store.get("q"), PROJECT, CATALOG).allowed)
    }

    // ---- Pasted images ----

    @Test
    fun aDiscardedDraftStaysGoneWhenItsPictureArrives() {
        val store = NewTaskFlowStore()
        val controller = NewTaskDraftController(QueueClient(emptyList()), store, scope)
        controller.setText("r", "Look")
        val reading = CountDownLatch(1)
        val job = SupervisorJob()
        val own = NewTaskDraftController(QueueClient(emptyList()), store, CoroutineScope(job + UnconfinedTestDispatcher()))
        own.addPastedImages("r", read = { reading.await(); listOf(ComposerAttachment("p", "a.jpg", AttachmentKind.IMAGE, "")) }) { _, _ -> error("added to a draft that is gone") }
        controller.discardDraft("r")
        reading.countDown()
        job.complete()
        runBlocking { job.join() }
        assertFalse("r" in store.all.value)
    }

    @Test
    fun sendWaitsForAPastedImage() {
        val store = NewTaskFlowStore()
        val controller = NewTaskDraftController(QueueClient(listOf(option("astra", "Codex", "codex"))), store, scope)
        controller.loadModels("r", PROJECT.ref)
        controller.setText("r", "Look")
        fun mayBeSent() = newTaskSendGate(store.get("r"), PROJECT, CATALOG).allowed
        assertTrue(mayBeSent())
        val reading = CountDownLatch(1)
        val added = CountDownLatch(1)
        controller.addPastedImages("r", read = { reading.await(); listOf(ComposerAttachment("p", "a.jpg", AttachmentKind.IMAGE, "")) }) { images, overflow ->
            assertEquals(1 to 0, images to overflow)
            added.countDown()
        }
        assertFalse("sent without its picture", mayBeSent())
        reading.countDown()
        added.await()
        val deadline = System.nanoTime() + 10_000_000_000L
        while (!mayBeSent() && System.nanoTime() < deadline) Thread.sleep(5)
        assertTrue(mayBeSent())
        assertEquals(listOf("a.jpg"), store.get("r").attachments.map { it.name })
    }

    /** ComposerImageConversion leaves animations alone, as React Native does, so one over the limit cannot be sent. */
    @Test
    fun anAnimationOver10MbIsLeftOut() {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val uri = Uri.parse("content://b25.parts/loop.gif")
        val provider = object : android.content.ContentProvider() {
            override fun onCreate() = true
            override fun getType(uri: Uri) = "image/gif"
            override fun query(uri: Uri, projection: Array<out String>?, selection: String?, args: Array<out String>?, order: String?) =
                android.database.MatrixCursor(arrayOf("_display_name", "_size")).apply { addRow(arrayOf<Any>("loop.gif", 11L * 1024 * 1024)) }
            override fun insert(uri: Uri, values: android.content.ContentValues?): Uri? = null
            override fun delete(uri: Uri, selection: String?, args: Array<out String>?) = 0
            override fun update(uri: Uri, values: android.content.ContentValues?, selection: String?, args: Array<out String>?) = 0
        }
        org.robolectric.shadows.ShadowContentResolver.registerProviderInternal("b25.parts", provider)
        assertEquals(emptyList<ComposerAttachment>(), pastedImageAttachments(context, listOf(uri)))
    }

    // ---- Branches ----

    @Test
    fun aBranchIsOfferedOnlyWhereItCanBeMade() {
        val search = BranchSearch(PROJECT.ref, "idea", load = NewTaskLoad.Loaded(Unit))
        val mac = CATALOG.environments.single()
        fun offered(mode: NewTaskWorkspaceMode = NewTaskWorkspaceMode.LOCAL, on: NewTaskEnvironment? = mac, found: BranchSearch? = search) = newBranchName(" idea ", found, mode, on)
        assertEquals("idea", offered())
        assertNull(offered(mode = NewTaskWorkspaceMode.WORKTREE))
        assertNull("no permission", offered(on = mac.copy(canWriteSourceControl = false)))
        assertNull("offline", offered(on = mac.copy(phase = NewTaskConnectionPhase.OFFLINE)))
        assertNull("a relayed machine keeps its checkout", offered(on = mac.copy(fleet = NewTaskFleetMachine("hub", NewTaskFleetStatus.ONLINE))))
        assertNull("still searching", offered(found = search.copy(load = NewTaskLoad.Loading)))
    }

    // ---- New project with its repository ----

    private class Computer(vararg answers: Pair<String, CoreValueResult<String>>) : LiveViewHostRpc {
        private val answers = answers.toMutableList()
        val sent = mutableListOf<Triple<String, JSONObject, String?>>()
        override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) = Unit
        override suspend fun performLiveViewRpc(environmentId: String?, method: String, params: JSONObject, clientRequestId: String?): CoreValueResult<String> {
            sent += Triple(method, params, clientRequestId)
            return answers.removeAt(answers.indexOfFirst { it.first == method }).second
        }
    }

    private val made = CoreValueResult.Success("""{"projectCreated":{"id":"p","workspaceRoot":"/p/my-app","commitError":"Tell Git who you are."}}""")
    private val lost = CoreValueResult.Failure("Request timed out.", isUnavailable = true)

    @Test
    fun aProjectWhoseAnswerWasLostIsNotMadeTwice() {
        val refused = CoreValueResult.Failure("No.", errorCode = "invalid_request")
        val computer = Computer("create_project" to lost, "create_project" to refused, "create_project" to made, "publish_repository" to CoreValueResult.Success("{}"))
        val publisher = NewProjectPublisher(scope)
        fun create(): NewProjectState { publisher.create(computer, HUB, "My App", "jun"); return publisher.state.value }
        assertEquals(NewProjectState.NotCreated("Request timed out.", unanswered = true), create())
        assertEquals(NewProjectState.NotCreated("No.", unanswered = false), create())
        assertEquals(NewProjectState.Done("Tell Git who you are."), create())
        val keys = computer.sent.filter { it.first == "create_project" }.map { it.third }
        assertEquals("the repeat is the same request", keys[0], keys[1])
        assertNotEquals("after an answer it is a new one", keys[1], keys[2])
    }

    @Test
    fun aPublishWithoutAnAnswerSaysSo() {
        val publisher = NewProjectPublisher(scope)
        publisher.create(Computer("create_project" to made, "publish_repository" to lost), HUB, "My App", "jun")
        assertEquals(NewProjectState.NotPublished("Request timed out.", unanswered = true, commitError = "Tell Git who you are."), publisher.state.value)
        publisher.consume()
        assertEquals(NewProjectState.Idle, publisher.state.value)
    }

    private companion object {
        const val HUB = "hub"
        val PROJECT = NewTaskProject(HUB, "goat", "goat", "/work/goat")
        val CATALOG = NewTaskCatalog(
            attached = true, hasConnections = true, hasLoadedProjects = true,
            environments = listOf(NewTaskEnvironment(HUB, "Hub Mac", NewTaskConnectionPhase.CONNECTED)), projects = listOf(PROJECT),
        )
    }
}
