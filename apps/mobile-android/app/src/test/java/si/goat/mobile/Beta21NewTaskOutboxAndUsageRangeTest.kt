package si.goat.mobile

import android.content.ContentProvider
import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.database.MatrixCursor
import android.net.Uri
import android.os.Looper
import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.node.RootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.text.AnnotatedString
import androidx.lifecycle.ViewModelProvider
import androidx.test.core.app.ApplicationProvider
import java.io.ByteArrayInputStream
import java.io.File
import java.time.Duration
import java.time.Instant
import java.time.ZoneId
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.android.controller.ActivityController
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowContentResolver
import si.goat.mobile.app.CutoverMigrationState
import si.goat.mobile.core.auth.NewTaskContextWireRecord
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.NewTaskConnectionPhase
import si.goat.mobile.core.models.NewTaskEnvironment
import si.goat.mobile.core.models.NewTaskModelCatalog
import si.goat.mobile.core.models.NewTaskProject
import si.goat.mobile.core.models.NewTaskProjectRef
import si.goat.mobile.core.models.NewTaskStartRequest
import si.goat.mobile.core.models.NewTaskStarted
import si.goat.mobile.core.models.NewTaskWorkspaceMode
import si.goat.mobile.core.rpc.CutoverGatedGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.adaptive.keyboard.HardwareKeyboardCommand
import si.goat.mobile.features.adaptive.keyboard.HardwareKeyboardCommandRegistry
import si.goat.mobile.features.adaptive.keyboard.LocalHardwareKeyboardCommands
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.prs.data.PullRequestListInput
import si.goat.mobile.features.prs.data.PullRequestListResult
import si.goat.mobile.features.prs.data.PullRequestListState
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.detail.ShareIntentIntake
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.features.threads.newtask.NewTaskDraftScreen
import si.goat.mobile.features.threads.newtask.NewTaskDraftState
import si.goat.mobile.features.threads.newtask.NewTaskFlow
import si.goat.mobile.features.threads.newtask.NewTaskFlowHolder
import si.goat.mobile.features.threads.newtask.NewTaskLoad
import si.goat.mobile.features.threads.newtask.NewTaskQueuedStart
import si.goat.mobile.features.threads.newtask.SharedPreferencesNewTaskDraftPersistence
import si.goat.mobile.features.threads.newtask.browsePath
import si.goat.mobile.features.threads.newtask.defaultSelection
import si.goat.mobile.features.threads.newtask.existingProjectAt
import si.goat.mobile.features.threads.newtask.parentDirectory
import si.goat.mobile.features.threads.newtask.pastedImageAttachments
import si.goat.mobile.features.threads.newtask.registerNewTaskDestinations
import si.goat.mobile.features.usage.ProviderSlashCommandParser
import si.goat.mobile.features.usage.UsageRange
import si.goat.mobile.features.usage.UsageViewModel
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatRouteParams
import si.goat.mobile.navigation.GoatThreadDraft
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.preview.PreviewGoatCoreClient

/** Polls [condition] for work on real threads (file copies, host answers), at most ten seconds. */
private fun waitFor(condition: () -> Boolean) {
    val deadline = System.nanoTime() + 10_000_000_000L
    while (!condition() && System.nanoTime() < deadline) {
        Thread.sleep(10) // discipline-allow: test-fixed-sleep poll step of a bounded wait for a condition
    }
}

/** Android Beta .21 lane A7: usage date ranges, New Task delivery and shared attachments. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta21NewTaskOutboxAndUsageRangeTest {
    private val mainDispatcher = UnconfinedTestDispatcher()

    @Before
    fun setUp() = Dispatchers.setMain(mainDispatcher)

    @After
    fun tearDown() = Dispatchers.resetMain()

    private fun aggregate(tokens: Long, cost: Double) = JSONObject()
        .put("eventCount", 1).put("inputTokens", tokens).put("cacheReadTokens", 0).put("cacheWriteTokens", 0)
        .put("outputTokens", 0).put("reasoningTokens", 0).put("totalTokens", tokens).put("effectiveCostUsd", cost)

    private fun usageResponse(omitMonth: Boolean = false): String {
        val windows = linkedMapOf("today" to 10L, "week7d" to 70L, "month30d" to 300L, "all" to 9_000L)
            .filterKeys { !(omitMonth && it == "month30d") }
        val ledger = JSONObject()
        val totals = JSONObject()
        windows.forEach { (key, tokens) ->
            ledger.put(key, JSONObject().put("window", key).put("totals", aggregate(tokens, tokens / 10.0)))
            totals.put(key, aggregate(tokens, tokens / 10.0))
        }
        val machine = JSONObject()
            .put("machine", JSONObject().put("nodeId", "node-mini").put("name", "Mac mini"))
            .put("status", "reporting").put("totals", totals)
        return JSONObject().put("usageLedger", ledger)
            .put("usageLedgerScope", JSONObject().put("machines", JSONArray().put(machine)).put("omittedMachines", 0))
            .toString()
    }

    private fun attachLiveClient(bridge: FakeNativeClientBridge, dispatcher: CoroutineDispatcher): LiveGoatCoreClient {
        val client = LiveGoatCoreClient(penChannel = PenChannel.DEV, bridge = bridge, ioDispatcher = dispatcher)
        bridge.emitChange(
            NativeClientChange(
                revision = 1L, kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = ENV,
                socketId = SOCKET, attachmentEpoch = 1L, connected = true,
            ),
        )
        bridge.emitInboundFrame(ENV, SOCKET, JSONObject().put("type", "phone_hello").put("environmentId", ENV).put("label", "Studio").toString())
        return client
    }

    /** The app's own chain: view model, cutover gate, live client, host. */
    private fun TestScope.usageViewModel(response: String): UsageViewModel {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge().apply { rpcResponder = { true to response } }
        val live = attachLiveClient(bridge, dispatcher)
        val gated = CutoverGatedGoatCoreClient(
            penChannel = PenChannel.DEV,
            cutoverState = MutableStateFlow<CutoverMigrationState>(CutoverMigrationState.NoLegacyData),
            underlyingProvider = { live },
            scope = backgroundScope,
            ioDispatcher = dispatcher,
        )
        runCurrent()
        return UsageViewModel(gated, "usage", { NOW_MS }, ZoneId.of("UTC"), autoLoad = false)
    }

    @Test
    fun p08_fleetTotalsFollowTheSelectedRange() = runTest(mainDispatcher) {
        val vm = usageViewModel(usageResponse())
        vm.selectAllMachines()
        for ((range, tokens) in listOf(
            UsageRange.DAY_1 to 10L, UsageRange.DAYS_7 to 70L, UsageRange.DAYS_30 to 300L, UsageRange.ALL to 9_000L,
        )) {
            vm.selectRange(range)
            runCurrent()
            val ledger = vm.uiState.value.scopedLedger
            assertEquals("summary for $range", tokens, ledger?.summary?.totalTokens)
            assertEquals("machine row for $range", tokens, ledger?.machines?.single()?.totalTokens)
            assertEquals("machine cost for $range", tokens / 10.0, ledger?.machines?.single()?.costUsd ?: -1.0, 0.0001)
        }
    }

    @Test
    fun p08_singleMachineTotalsFollowTheSelectedRange() = runTest(mainDispatcher) {
        val vm = usageViewModel(usageResponse())
        vm.selectRange(UsageRange.DAYS_7)
        vm.selectPeerMachine("node-mini", "Mac mini")
        runCurrent()
        assertEquals(70L, vm.uiState.value.scopedLedger?.summary?.totalTokens)
        vm.selectRange(UsageRange.DAYS_30)
        runCurrent()
        assertEquals(300L, vm.uiState.value.scopedLedger?.summary?.totalTokens)
    }

    @Test
    fun p08_missingWindowIsNotReportedAsAllTime() = runTest(mainDispatcher) {
        val vm = usageViewModel(usageResponse(omitMonth = true))
        vm.selectRange(UsageRange.DAYS_30)
        vm.selectAllMachines()
        runCurrent()
        val machine = vm.uiState.value.scopedLedger?.machines?.single()
        assertEquals("node-mini", machine?.nodeId)
        assertNull(machine?.totalTokens)
        assertNull(machine?.costUsd)
    }

    private fun prStart() = NewTaskStartRequest(
        requestId = "req-pr", environmentId = ENV, projectId = "proj-goat", workspaceRoot = "/work/goat",
        workspaceMode = NewTaskWorkspaceMode.WORKTREE, branch = "feat/x", worktreePath = null, startFromOrigin = true,
        pullRequestReference = "https://github.com/goat-si/goat/pull/42",
        selection = ComposerSelection(modelId = "", modelLabel = ""), text = "Fix it", attachments = emptyList(),
    )

    private fun checkoutResponse(worktreePath: String?, onHead: Boolean) = JSONObject().put(
        "gitPreparePullRequestThread",
        JSONObject().put("branch", "pr/42").put("worktreePath", worktreePath ?: JSONObject.NULL).put("isOnPullRequestHead", onHead),
    ).toString()

    @Test
    fun p120_pullRequestIsCheckedOutBeforeTheThreadStarts() = runTest(mainDispatcher) {
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { rpc ->
            true to if (rpc.method == "git_prepare_pull_request_thread") checkoutResponse("/work/.wt/pr-42", true) else """{"threadId":"thr-new"}"""
        }
        val live = attachLiveClient(bridge, UnconfinedTestDispatcher(testScheduler))
        val result = live.startNewTask(prStart())
        assertTrue("start: $result", result is CoreValueResult.Success)
        assertEquals(
            listOf("git_prepare_pull_request_thread", "start_thread"),
            bridge.sentRpcs.map { it.method }.filter { it == "git_prepare_pull_request_thread" || it == "start_thread" },
        )
        val checkout = JSONObject(bridge.sentRpcs.first { it.method == "git_prepare_pull_request_thread" }.paramsJson)
        assertEquals("/work/goat", checkout.getString("cwd"))
        assertEquals("https://github.com/goat-si/goat/pull/42", checkout.getString("reference"))
        assertEquals("worktree", checkout.getString("mode"))
        val start = JSONObject(bridge.sentRpcs.last { it.method == "start_thread" }.paramsJson)
        assertEquals("/work/.wt/pr-42", start.getString("cwd"))
        assertEquals("root", start.getJSONObject("workspaceStrategy").getString("type"))
        assertEquals("pr/42", start.getJSONObject("workspaceStrategy").getString("branch"))
    }

    @Test
    fun p120_staleOrMissingPullRequestWorktreeStartsNothing() = runTest(mainDispatcher) {
        for (response in listOf(checkoutResponse(null, true), checkoutResponse("/work/.wt/pr-42", false))) {
            val bridge = FakeNativeClientBridge()
            bridge.rpcResponder = { rpc -> true to if (rpc.method == "git_prepare_pull_request_thread") response else """{"threadId":"thr-new"}""" }
            val live = attachLiveClient(bridge, UnconfinedTestDispatcher(testScheduler))
            assertTrue(live.startNewTask(prStart()) is CoreValueResult.Failure)
            assertTrue(bridge.sentRpcs.none { it.method == "start_thread" })
        }
    }

    @Test
    fun p180_sharedFileIsCopiedIntoTheAppBeforeItsPermissionExpires() {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val uri = Uri.parse("content://com.example.photos/shot.png")
        val bytes = ByteArray(4_096) { (it % 251).toByte() }
        shadowOf(context.contentResolver).registerInputStream(uri, ByteArrayInputStream(bytes))
        val drafts = ThreadDraftStore()
        val intent = Intent(Intent.ACTION_SEND).setType("image/png").putExtra(Intent.EXTRA_STREAM, uri)
        ShareIntentIntake.routeShareIntent(
            context, intent, GoatThreadRef(ENV, "thr-1"), { env, thread -> "$env::$thread" }, drafts,
            mimeResolver = { "image/png" }, metadataResolver = { "shot.png" to bytes.size.toLong() },
        )
        fun shared() = drafts.get("$ENV::thr-1").attachments.single()
        waitFor { shared().uriString.orEmpty().startsWith("file:") }
        assertEquals("file", Uri.parse(shared().uriString).scheme)
        assertArrayEquals(bytes, File(Uri.parse(shared().uriString).path!!).readBytes())
        assertEquals("shot.png", shared().name)
    }

    private class OutboxClient(connected: Boolean) : GoatCoreClient by PreviewGoatCoreClient() {
        val catalog = MutableStateFlow(catalog(connected))
        val starts = mutableListOf<NewTaskStartRequest>()
        val answers = ArrayDeque<CoreValueResult<NewTaskStarted>>()
        override val newTaskCatalog = catalog
        override suspend fun loadNewTaskModels(environmentId: String, projectId: String) =
            CoreValueResult.Success(NewTaskModelCatalog(listOf(MODEL), MODEL.defaultSelection()))

        override suspend fun startNewTask(request: NewTaskStartRequest): CoreValueResult<NewTaskStarted> {
            starts += request
            return answers.removeFirstOrNull() ?: CoreValueResult.Success(NewTaskStarted(ENV, "thr-queued"))
        }

        fun connect(connected: Boolean) {
            catalog.value = catalog(connected)
        }

        private fun catalog(connected: Boolean) = NewTaskCatalog(
            attached = true, hasConnections = true, hasLoadedProjects = true, projects = listOf(PROJECT),
            environments = listOf(
                NewTaskEnvironment(ENV, "Studio", if (connected) NewTaskConnectionPhase.CONNECTED else NewTaskConnectionPhase.OFFLINE),
            ),
        )
    }

    private fun draftOn(holder: NewTaskFlowHolder, id: String = "draft-1") = holder.store.update(id) {
        it.copy(
            project = PROJECT.ref, text = "Fix the build", models = NewTaskLoad.Loaded(listOf(MODEL)),
            modelsFor = PROJECT.ref, selection = MODEL.defaultSelection(),
        )
    }

    private fun newHolder() = NewTaskFlowHolder(ApplicationProvider.getApplicationContext())

    @Test
    fun p155_anOfflineTaskWaitsAndStartsOnceWhenTheMachineReturns() = runTest(mainDispatcher) {
        val client = OutboxClient(connected = false)
        val holder = newHolder()
        val controller = holder.controller(client)
        draftOn(holder)
        controller.send("draft-1", PROJECT)
        runCurrent()
        assertEquals("nothing is sent offline", 0, client.starts.size)
        assertEquals("Fix the build", holder.store.pendingDrafts().single().text)
        client.connect(true)
        runCurrent()
        assertEquals(listOf("draft-1"), client.starts.map { it.requestId })
        assertTrue("a started draft leaves the list", holder.store.pendingDrafts().isEmpty())
        client.connect(false)
        client.connect(true)
        runCurrent()
        assertEquals("never sent twice", 1, client.starts.size)
    }

    @Test
    fun p155_aDroppedConnectionRetriesTheSameRequest() = runTest(mainDispatcher) {
        val client = OutboxClient(connected = false)
        client.answers += CoreValueResult.Failure("Host is not connected.", isUnavailable = true)
        val holder = newHolder()
        val controller = holder.controller(client)
        draftOn(holder)
        controller.send("draft-1", PROJECT)
        client.connect(true)
        runCurrent()
        assertEquals(1, client.starts.size)
        advanceTimeBy(120_000)
        assertEquals(listOf("draft-1", "draft-1"), client.starts.map { it.requestId })
    }

    @Test
    fun p155_aRefusedTaskReturnsToTheDraft() = runTest(mainDispatcher) {
        val client = OutboxClient(connected = false)
        client.answers += CoreValueResult.Failure("Project was removed.")
        val holder = newHolder()
        val controller = holder.controller(client)
        draftOn(holder)
        controller.send("draft-1", PROJECT)
        client.connect(true)
        advanceTimeBy(600_000)
        assertEquals("a refusal is not retried", 1, client.starts.size)
        assertEquals("Fix the build", holder.store.pendingDrafts().single().text)
    }

    @Test
    fun p155_aQueuedTaskSurvivesAnAppRestart() = runTest(mainDispatcher) {
        val before = newHolder()
        val offline = before.controller(OutboxClient(connected = false))
        draftOn(before)
        offline.send("draft-1", PROJECT)
        runCurrent()
        val client = OutboxClient(connected = true)
        newHolder().controller(client)
        runCurrent()
        assertEquals(listOf("draft-1"), client.starts.map { it.requestId })
        assertEquals("Fix the build", client.starts.single().text)
    }

    @Test
    fun p155_anOpenOrEditedDraftIsNotSentBehindThePersonsBack() = runTest(mainDispatcher) {
        val client = OutboxClient(connected = false)
        val holder = newHolder()
        val controller = holder.controller(client)
        draftOn(holder)
        controller.send("draft-1", PROJECT)
        holder.store.activeRequestId = "draft-1"
        client.connect(true)
        runCurrent()
        assertEquals("open on screen", 0, client.starts.size)
        controller.setText("draft-1", "Fix the build and")
        holder.store.activeRequestId = null
        advanceTimeBy(120_000)
        assertEquals("edited but not sent again", 0, client.starts.size)
        assertEquals("Fix the build and", holder.store.pendingDrafts().single().text)
    }

    @Test
    fun p180_newTaskFilesAreCopiedIntoTheApp() = runTest(mainDispatcher) {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val uri = Uri.parse("content://com.example.photos/new-task.png")
        shadowOf(context.contentResolver).registerInputStream(uri, ByteArrayInputStream(byteArrayOf(1, 2, 3)))
        val holder = newHolder()
        val controller = holder.controller(OutboxClient(connected = false))
        draftOn(holder)
        controller.addAttachments("draft-1", listOf(ComposerAttachment(id = "a1", name = "new-task.png", kind = AttachmentKind.IMAGE, sizeLabel = "3 B", uriString = uri.toString(), mimeType = "image/png", sizeBytes = 3L)))
        fun current() = holder.store.get("draft-1").attachments.single().uriString.orEmpty()
        waitFor { current().startsWith("file:") }
        assertArrayEquals(byteArrayOf(1, 2, 3), File(Uri.parse(current()).path!!).readBytes())
    }

    private companion object {
        val PROJECT = NewTaskProject(ENV, "proj-goat", "goat", "/work/goat")
        val MODEL = ComposerModelOption("m1", "Model One", "Codex", listOf("High"), listOf("Code"))
        const val ENV = "env-hub-1"
        const val SOCKET = "pen-env-hub-1-1"
        val NOW_MS: Long = Instant.parse("2026-12-22T09:00:00Z").toEpochMilli()
    }
}

/** The New Task and Add project screens as the person sees them. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp")
class Beta21NewTaskScreensTest {
    private val rpcs = mutableListOf<Triple<String?, String, JSONObject>>()
    private val pullRequestInputs = mutableListOf<PullRequestListInput>()

    private val activities = mutableListOf<ActivityController<ComponentActivity>>()

    @Before
    fun useAndroidMain() = Dispatchers.resetMain()

    /** An activity left open would stay in the window list that later screen tests read. */
    @After
    fun closeActivities() {
        activities.forEach { it.pause().stop().destroy() }
        idle()
    }

    private fun machine(id: String, label: String) = NewTaskEnvironment(id, label, NewTaskConnectionPhase.CONNECTED)

    private val catalog = NewTaskCatalog(
        attached = true, hasConnections = true, hasLoadedProjects = true,
        environments = listOf(machine("mac", "Mac"), machine("box", "Linux box")),
        projects = listOf(
            NewTaskProject("mac", "p-mac", "goat", "/work/goat"),
            NewTaskProject("box", "p-box", "goat", "/home/jun/goat"),
        ),
    )

    private inner class ScreenClient : GoatCoreClient by PreviewGoatCoreClient(), LiveViewHostRpc {
        override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) = Unit

        override val newTaskCatalog = MutableStateFlow(catalog)
        override suspend fun loadNewTaskModels(environmentId: String, projectId: String) =
            CoreValueResult.Success(NewTaskModelCatalog(listOf(UI_MODEL), UI_MODEL.defaultSelection()))

        override suspend fun listPullRequests(environmentId: String, input: PullRequestListInput): CoreValueResult<PullRequestListResult> {
            pullRequestInputs += input
            val preview = PreviewGoatCoreClient()
            val environments = (preview.loadPullRequestEnvironments() as CoreValueResult.Success).value
            val lists = environments.mapNotNull {
                (preview.listPullRequests(it.id, PullRequestListInput(PullRequestListState.ALL)) as? CoreValueResult.Success)?.value
            }
            val list = lists.first { it.entries.isNotEmpty() }
            return CoreValueResult.Success(list.copy(entries = listOf(list.entries.first().copy(number = 42, title = "Fix usage range"))))
        }

        override suspend fun performLiveViewRpc(environmentId: String?, method: String, params: JSONObject, clientRequestId: String?): CoreValueResult<String> {
            rpcs += Triple(environmentId, method, params)
            if (method != "browse_directory") return CoreValueResult.Success("{}")
            val entries = JSONArray()
            for (i in 1..20) entries.put(JSONObject().put("name", "folder-$i").put("fullPath", "/home/jun/folder-$i"))
            return CoreValueResult.Success(JSONObject().put("directoryBrowse", JSONObject().put("parentPath", "/home/jun").put("entries", entries)).toString())
        }
    }

    private fun idle() = shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(600))

    private fun waitUntil(condition: () -> Boolean) = waitFor { idle(); condition() }

    private fun nodes(): List<SemanticsNode> {
        fun collect(node: SemanticsNode): List<SemanticsNode> = listOf(node) + node.children.flatMap(::collect)
        fun roots(view: View): List<RootForTest> = buildList {
            if (view is RootForTest) add(view)
            if (view is ViewGroup) for (i in 0 until view.childCount) addAll(roots(view.getChildAt(i)))
        }
        val global = Class.forName("android.view.WindowManagerGlobal")
        val instance = global.getMethod("getInstance").invoke(null)
        @Suppress("UNCHECKED_CAST")
        val views = global.getDeclaredField("mViews").apply { isAccessible = true }.get(instance) as List<View>
        return views.flatMap(::roots).flatMap { collect(it.semanticsOwner.rootSemanticsNode) }
    }

    private fun SemanticsNode.label() = config.getOrNull(SemanticsProperties.Text)?.joinToString("") { it.text }.orEmpty()
    private fun texts() = nodes().map { it.label() }.filter { it.isNotEmpty() }

    private fun tap(text: String) {
        var node: SemanticsNode? = nodes().last { it.label() == text }
        while (node != null && node.config.getOrNull(SemanticsActions.OnClick) == null) node = node.parent
        checkNotNull(node) { "nothing to tap for $text" }.config[SemanticsActions.OnClick].action!!.invoke()
        idle()
    }

    private fun show(route: GoatRoute, client: GoatCoreClient, keys: HardwareKeyboardCommandRegistry = HardwareKeyboardCommandRegistry(), prepare: (NewTaskFlow) -> Unit = {}): GoatNavigator {
        val registry = GoatDestinationRegistry()
        registry.registerNewTaskDestinations(client, ThreadDraftStore())
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup().also { activities += it }
        val holder = ViewModelProvider(controller.get())[NewTaskFlowHolder::class.java]
        val flow = NewTaskFlow(holder.store, holder.controller(client))
        registry.register(GoatRouteName.Thread) { shown ->
            val draft = ((shown as GoatRoute.Thread).target as GoatThreadTarget.Draft).draft
            NewTaskDraftScreen(draft, client, flow)
        }
        prepare(flow)
        val navigator = GoatNavigator(GoatNavigationState(), registry)
        navigator.navigate(route)
        controller.get().setContent {
            GoatNativeTheme {
                CompositionLocalProvider(LocalGoatNavigator provides navigator, LocalHardwareKeyboardCommands provides keys) {
                    navigator.topRoute?.let { registry.Content(it) }
                }
            }
        }
        idle()
        return navigator
    }

    private val draftRoute = GoatRoute.Thread(GoatThreadTarget.Draft(GoatThreadDraft("ui-draft", "mac", "p-mac")))

    private fun showDraft(text: String, keys: HardwareKeyboardCommandRegistry = HardwareKeyboardCommandRegistry()) =
        show(draftRoute, ScreenClient(), keys) { flow -> flow.controller.setText("ui-draft", text) }

    @Test
    fun p103_hashListsTheProjectsPullRequests() {
        showDraft("#4")
        waitUntil { texts().any { it.contains("#42") } }
        assertTrue("popover: ${texts()}", texts().any { it.contains("#42 Fix usage range") })
        assertEquals("/work/goat", pullRequestInputs.last().projectId)
        assertEquals("4", pullRequestInputs.last().query)
    }

    @Test
    fun p104_slashListsTheProvidersOwnCommands() {
        ProviderSlashCommandParser.parseAndStore(
            "mac", "mac",
            JSONArray().put(
                JSONObject().put("instanceId", "codex").put("driver", "codex").put("models", JSONArray().put(JSONObject().put("slug", "m1")))
                    .put("slashCommands", JSONArray().put(JSONObject().put("name", "deep-review").put("description", "Review deeply"))),
            ),
        )
        try {
            showDraft("/deep")
            assertTrue("popover: ${texts()}", texts().any { it.startsWith("/deep-review") })
        } finally {
            ProviderSlashCommandParser.clearEnvironment("mac")
        }
    }

    @Test
    fun p173_everyFolderCanBeReachedAndTheParentOpened() {
        show(GoatRoute.AddProjectLocal(GoatRouteParams(mapOf("environmentId" to "mac"))), ScreenClient())
        waitUntil { "folder-1" in texts() }
        val list = nodes().firstOrNull { it.config.getOrNull(SemanticsProperties.TestTag) == "add-project-folders" }
        checkNotNull(list) { "no folder list: ${texts()}" }.config[SemanticsActions.ScrollToIndex].action!!.invoke(20)
        idle()
        assertTrue("folders: ${texts()}", "folder-20" in texts())
        list.config[SemanticsActions.ScrollToIndex].action!!.invoke(0)
        idle()
        tap("Parent folder")
        assertEquals("/home/", rpcs.last { it.second == "browse_directory" }.third.getString("partialPath"))
    }

    @Test
    fun p290_aFolderThatIsAlreadyAProjectIsNotAddedTwice() {
        show(GoatRoute.AddProjectLocal(GoatRouteParams(mapOf("environmentId" to "mac"))), ScreenClient())
        waitUntil { "folder-1" in texts() }
        tap("Linux box")
        waitUntil { rpcs.any { it.first == "box" } && "folder-1" in texts() }
        assertEquals("the chosen machine is browsed", "box", rpcs.last { it.second == "browse_directory" }.first)
        val path = nodes().first { it.config.getOrNull(SemanticsProperties.EditableText)?.text == "/home/jun" }
        path.config[SemanticsActions.SetText].action!!.invoke(AnnotatedString("/home/jun/goat/"))
        idle()
        tap("Add project")
        assertTrue("alert: ${texts()}", "Project already exists" in texts())
        assertTrue(rpcs.none { it.second == "create_project" })
    }

    @Test
    fun p2100_cycleHostMovesTheDraftToTheNextMachine() {
        val keys = HardwareKeyboardCommandRegistry()
        val navigator = showDraft("keep me", keys)
        assertTrue("shortcut handled", keys.dispatch(HardwareKeyboardCommand.CycleHost))
        idle()
        val draft = ((navigator.topRoute as GoatRoute.Thread).target as GoatThreadTarget.Draft).draft
        assertEquals("box" to "p-box", draft.environmentId to draft.projectId)
        assertTrue("text kept: ${nodes().mapNotNull { it.config.getOrNull(SemanticsProperties.EditableText)?.text }}", nodes().any { it.config.getOrNull(SemanticsProperties.EditableText)?.text == "keep me" })
    }

    @Test
    fun p173_folderPathRules() {
        assertEquals(listOf("~", "~", "/home/jun/", "/home/jun/", "C:\\src\\"), listOf("", "~", "/home/jun", "/home/jun/", "C:\\src").map(::browsePath))
        assertEquals("/home", parentDirectory("/home/jun/"))
        assertEquals("/", parentDirectory("/home"))
        assertEquals("C:\\", parentDirectory("C:\\src"))
        for (root in listOf("/", "", "C:\\")) assertNull(parentDirectory(root))
        assertEquals("p-mac", existingProjectAt(catalog, "mac", "/work/goat/")?.id)
        assertNull("another machine's folder", existingProjectAt(catalog, "box", "/work/goat"))
    }

    @Test
    fun p108_onlyImagesTheHostTakesArePasted() {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val png = Uri.parse("content://clip.test/one.png")
        val svg = Uri.parse("content://clip.test/two.svg")
        val provider = object : ContentProvider() {
            override fun onCreate() = true
            override fun getType(uri: Uri) = if (uri == png) "image/png" else "image/svg+xml"
            override fun query(uri: Uri, projection: Array<out String>?, selection: String?, args: Array<out String>?, order: String?) =
                MatrixCursor(arrayOf("_display_name", "_size")).apply { addRow(arrayOf<Any>("one.png", 2_048L)) }
            override fun insert(uri: Uri, values: ContentValues?): Uri? = null
            override fun delete(uri: Uri, selection: String?, args: Array<out String>?) = 0
            override fun update(uri: Uri, values: ContentValues?, selection: String?, args: Array<out String>?) = 0
        }
        ShadowContentResolver.registerProviderInternal("clip.test", provider)
        val pasted = pastedImageAttachments(context, listOf(png, svg)).single()
        assertEquals("one.png", pasted.name)
        assertEquals("image/png", pasted.mimeType)
        assertEquals(2_048L, pasted.sizeBytes)
        assertEquals(AttachmentKind.IMAGE, pasted.kind)
    }

    @Test
    fun p155_aSavedQueuedDraftKeepsItsModelAccountAndMentions() {
        val prefs = ApplicationProvider.getApplicationContext<Context>().getSharedPreferences("a7-queue", Context.MODE_PRIVATE)
        val persistence = SharedPreferencesNewTaskDraftPersistence(prefs)
        val mention = NewTaskContextWireRecord.Thread("thr_1", "1", "Old work", "node-1", "Studio")
        val app = NewTaskContextWireRecord.App("app_x", "com.x", "X")
        val saved = NewTaskDraftState(
            requestId = "r", project = NewTaskProjectRef("mac", "p-mac"), text = "go",
            selection = UI_MODEL.defaultSelection().copy(providerInstanceId = "codex-work"),
            queued = NewTaskQueuedStart(5L, "m1", failedUploads = 2, contextRecords = listOf(mention, app)),
        )
        persistence.save(saved, 1L)
        val loaded = persistence.load().single().first
        assertEquals(saved.queued, loaded.queued)
        assertEquals("codex-work", loaded.selection?.providerInstanceId)
    }

    private companion object {
        val UI_MODEL = ComposerModelOption("m1", "Model One", "Codex", listOf("High"), listOf("Code"), providerInstanceId = "codex")
    }
}
