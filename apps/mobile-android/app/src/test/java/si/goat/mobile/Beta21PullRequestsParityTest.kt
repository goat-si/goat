package si.goat.mobile

import android.os.Looper
import android.view.View
import android.view.ViewGroup
import androidx.activity.compose.setContent
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.node.RootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import androidx.lifecycle.ViewModelProvider
import java.time.Duration
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.app.MainActivity
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.ffi.RustCardQueryCursor
import si.goat.mobile.core.ffi.RustNormalizedHostFrame
import si.goat.mobile.core.ffi.RustRootCardsPageQuery
import si.goat.mobile.core.ffi.RustShellCardV3Record
import si.goat.mobile.core.ffi.RustShellCardsPage
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.PairingHostPersistence
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.transport.PersistedPairedHost
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.prs.data.PullRequestAction
import si.goat.mobile.features.prs.data.PullRequestActionInput
import si.goat.mobile.features.prs.data.PullRequestDetail
import si.goat.mobile.features.prs.data.PullRequestEnvironment
import si.goat.mobile.features.prs.data.PullRequestIdentity
import si.goat.mobile.features.prs.data.PullRequestListInput
import si.goat.mobile.features.prs.data.PullRequestListResult
import si.goat.mobile.features.prs.data.PullRequestListState
import si.goat.mobile.features.prs.data.PullRequestPairingScopes
import si.goat.mobile.features.prs.data.PullRequestRef
import si.goat.mobile.features.prs.data.PullRequestRefreshSignals
import si.goat.mobile.features.prs.data.PullRequestRoutes
import si.goat.mobile.features.prs.data.PullRequestTarget
import si.goat.mobile.features.prs.data.ThreadCardLookup
import si.goat.mobile.features.prs.data.ThreadPullRequestWatchStates
import si.goat.mobile.features.prs.detail.PullRequestActionsLogic
import si.goat.mobile.features.prs.detail.PullRequestAgentTask
import si.goat.mobile.features.prs.detail.PullRequestDetailViewModel
import si.goat.mobile.features.prs.list.InMemoryPullRequestListPreferencesStore
import si.goat.mobile.features.prs.list.PullRequestListDiskCache
import si.goat.mobile.features.prs.list.PullRequestListStateHolder
import si.goat.mobile.features.prs.list.PullRequestListUiState
import si.goat.mobile.features.prs.registerPullRequestDestinations
import si.goat.mobile.features.pullrequests.previewClientWithOfflineMachine
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.features.threads.newtask.NewTaskFlowHolder
import si.goat.mobile.features.threads.newtask.NewTaskFlowStore
import si.goat.mobile.core.models.NewTaskWorkspaceMode
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.navigation.LocalGoatNavigator

/**
 * Android Beta .21 Lane A10: PR watch state (P1-21), PR helper prompts (P1-70), offline PR list (P2-40),
 * pairing write permission (P2-85) and the single-file thread and helper toolbar (P2-86).
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xxhdpi")
class Beta21PullRequestsParityTest {
    private val scopes = mutableListOf<CoroutineScope>()
    private val tempDirs = mutableListOf<java.io.File>()
    private val linkedTarget = PullRequestTarget("host-mac-lan", "proj-goat", "goat-si/goat", 6537)
    private val unlinkedTarget = linkedTarget.copy(number = 6550)
    private val prUrl = "https://github.com/goat-si/goat/pull/42"

    @After
    fun tearDown() {
        scopes.forEach { it.cancel() }
        scopes.clear()
        tempDirs.forEach { it.deleteRecursively() }
    }

    private fun TestScope.ownScope(): CoroutineScope =
        CoroutineScope(SupervisorJob() + StandardTestDispatcher(testScheduler)).also { scopes += it }

    // ---- Live client harness ----

    private fun liveClient(
        bridge: FakeNativeClientBridge,
        dispatcher: kotlinx.coroutines.CoroutineDispatcher,
        scopesJson: JSONArray? = null,
        secretStore: SecureSecretStore? = null,
    ): LiveGoatCoreClient {
        val client = LiveGoatCoreClient(penChannel = PenChannel.DEV, bridge = bridge, ioDispatcher = dispatcher, secretStore = secretStore)
        openSocket(bridge)
        val hello = JSONObject().put("type", "phone_hello").put("environmentId", ENV).put("label", "Studio")
        scopesJson?.let { hello.put("scopes", it) }
        bridge.emitInboundFrame(ENV, SOCKET, hello.toString())
        emitProjects(bridge)
        return client
    }

    private fun openSocket(bridge: FakeNativeClientBridge) {
        bridge.emitChange(
            NativeClientChange(
                revision = 1L, kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = ENV,
                socketId = SOCKET, attachmentEpoch = 1L, connected = true,
            ),
        )
    }

    private fun emitProjects(bridge: FakeNativeClientBridge) {
        bridge.emitInboundFrame(
            ENV, SOCKET,
            JSONObject().put("type", "projects").put(
                "projects",
                JSONArray().put(JSONObject().put("id", "proj-goat").put("title", "goat").put("workspaceRoot", "/work/goat")),
            ).toString(),
        )
        bridge.emitInboundFrame(
            ENV, SOCKET,
            JSONObject().put("type", "fleet_summary").put(
                "machines",
                JSONArray().put(JSONObject().put("nodeId", ENV).put("name", "Studio").put("isLocal", true).put("online", true)),
            ).toString(),
        )
    }

    private fun card(watching: Boolean?): JSONObject = JSONObject()
        .put("id", "thr-1").put("title", "Fix cache").put("cwd", "/work/goat").put("projectId", "proj-goat")
        .put(
            "pullRequests",
            JSONArray().put(
                JSONObject().put("host", "GitHub.com").put("repository", "Goat-si/goat").put("number", 42)
                    .put("url", prUrl).put("state", "open").put("title", "Fix cache").put("isDraft", false)
                    .put("headBranch", "fix").put("baseBranch", "main").apply { watching?.let { put("watching", it) } },
            ),
        )

    private fun FakeNativeClientBridge.emitCard(card: JSONObject) {
        emitInboundFrame(ENV, SOCKET, JSONObject().put("type", "card_changed").put("card", card).toString())
        emitInboundFrame(ENV, SOCKET, """{"type":"cards_caught_up","subId":"sub-cards","cursor":{"epoch":"e1","seq":${card.toString().length}}}""")
    }

    private fun FakeNativeClientBridge.answerThreadPullRequests(watchingField: Boolean? = null) {
        rpcResponder = { rpc ->
            when (rpc.method) {
                "thread_pull_request" -> true to JSONObject().put(
                    "threadPullRequest",
                    JSONObject().put(
                        "pullRequests",
                        JSONArray().put(
                            JSONObject().put("host", "github.com").put("repository", "goat-si/goat").put("number", 42)
                                .put("url", prUrl).put("state", "open").put("title", "Fix cache").put("isDraft", false)
                                .apply { watchingField?.let { put("watching", it) } },
                        ),
                    ),
                ).toString()
                else -> true to "{}"
            }
        }
    }

    private suspend fun LiveGoatCoreClient.watched(): Boolean =
        (loadThreadPullRequests(ENV, "thr-1") as CoreValueResult.Success).value.single().watching

    // ---- P1-21: watch state ----

    @Test
    fun p1_21_aWatchOnTheThreadCardShowsAsWatched() = runTest {
        val bridge = FakeNativeClientBridge()
        val client = liveClient(bridge, UnconfinedTestDispatcher(testScheduler))
        bridge.answerThreadPullRequests()
        bridge.emitCard(card(watching = true))
        assertTrue("the host answer has no watch field, so the card must supply it", client.watched())
        bridge.emitCard(card(watching = null))
        assertFalse("a watch that ended on the card must not stay", client.watched())
    }

    @Test
    fun p1_21_aChangedWatchShowsBeforeTheCardCatchesUp() = runTest {
        val bridge = FakeNativeClientBridge()
        val client = liveClient(bridge, UnconfinedTestDispatcher(testScheduler))
        bridge.answerThreadPullRequests()
        bridge.emitCard(card(watching = true))
        assertTrue(client.watched())
        assertTrue(client.setThreadPullRequestWatch(ENV, "thr-1", prUrl, watching = false) is CoreValueResult.Success)
        assertFalse("the card still says watching, but the host accepted the stop", client.watched())
        bridge.emitCard(card(watching = null))
        assertFalse(client.watched())
        bridge.emitCard(card(watching = true))
        assertTrue("a later watch from another device must show", client.watched())
    }

    @Test
    fun p1_21_theHostsOwnAnswerWinsOverTheCard() = runTest {
        val bridge = FakeNativeClientBridge()
        val client = liveClient(bridge, UnconfinedTestDispatcher(testScheduler))
        bridge.emitCard(card(watching = true))
        bridge.answerThreadPullRequests(watchingField = false)
        assertFalse(client.watched())
        bridge.answerThreadPullRequests(watchingField = true)
        assertTrue(client.watched())
    }

    @Test
    fun p1_21_anAcceptedChangeGivesWayWhenTheCardNeverConfirmsIt() {
        var now = 0L
        val states = ThreadPullRequestWatchStates { now }
        val pr = PullRequestIdentity.of("github.com", "goat-si/goat", 42)
        states.accept("t", pr, watching = true)
        assertTrue(states.resolve("t", pr, answered = null, card = emptyMap()))
        assertFalse("another thread is not affected", states.resolve("other", pr, answered = null, card = emptyMap()))
        now = 31_000L
        assertFalse(states.resolve("t", pr, answered = null, card = mapOf(pr to false)))
    }

    @Test
    fun p1_21_theCardLookupReadsRootAndChildCardsAcrossPages() {
        val queries = mutableListOf<RustRootCardsPageQuery>()
        fun record(id: String) = RustShellCardV3Record(
            machineId = ENV, threadId = id, projectId = "proj-goat", parentThreadId = null, title = id, status = "ready",
            running = false, needsYou = false, archived = false, updatedAtMs = 1L, cardSeq = 1L,
            payload = JSONObject().put("id", id).toString().toByteArray(),
        )
        val next = RustCardQueryCursor(1L, "a", ENV)
        val lookup = ThreadCardLookup(
            cardsPage = { query ->
                queries += query
                when {
                    query.search != null -> RustShellCardsPage(emptyList(), null, false)
                    query.cursor == null -> RustShellCardsPage(listOf(record("a")), next, true)
                    else -> RustShellCardsPage(listOf(record("thr-1")), null, false)
                }
            },
            savedCards = { null },
        )
        assertEquals("thr-1", lookup.find(setOf(ENV), "thr-1", "Renamed since")?.optString("id"))
        assertEquals(listOf("Renamed since", null, null), queries.map { it.search })
        assertTrue("false would leave out every root card", queries.all { it.rootOnly == null && it.archived == null })
        assertNull(lookup.find(setOf(ENV), "missing", null))
    }

    // ---- P1-70: helper prompts ----

    @Test
    fun p1_70_everyHelperPromptReachesTheNewTaskDraftWithItsPullRequestAndFile() = runTest {
        val store = NewTaskFlowStore()
        val vm = PullRequestDetailViewModel(
            unlinkedTarget, previewClientWithOfflineMachine(), ThreadDraftStore(persistence = null), ownScope(),
            StandardTestDispatcher(testScheduler), newTaskDrafts = { store },
        )
        advanceUntilIdle()
        vm.setCanStartNewThread(true)
        val opened = vm.selectAgentEvent("explain", filePath = "src/a \"b\".kt") as GoatThreadTarget.Draft
        val draft = store.get(opened.draft.requestId)
        assertTrue(draft.text, draft.text.startsWith("https://"))
        assertTrue(draft.text, "File: \"src/a \\\"b\\\".kt\"" in draft.text)
        assertTrue(draft.text, "Explain this pull request" in draft.text)
        assertEquals("proj-goat", draft.project?.projectId)
        assertEquals(vm.state.value.detail?.headBranch, draft.selectedBranch)
    }

    @Test
    fun p1_70_aPromptThePersonEditedIsKeptWhole() = runTest {
        val drafts = ThreadDraftStore(persistence = null)
        val vm = PullRequestDetailViewModel(
            linkedTarget, previewClientWithOfflineMachine(), drafts, ownScope(), StandardTestDispatcher(testScheduler),
        )
        advanceUntilIdle()
        val key = "thread-review-6537"
        vm.selectAgentEvent("explain")
        val edited = drafts.get(key).draftText + " Except the generated files."
        drafts.mutate(key) { it.copy(draftText = edited) }
        vm.selectAgentEvent("explain")
        val text = drafts.get(key).draftText
        assertTrue(text, text.startsWith(edited))
        assertTrue(text, text.endsWith("Do not change any code."))
    }

    @Test
    fun p1_70_anotherHelperReplacesTheEarlierPromptAndKeepsTypedText() = runTest {
        val drafts = ThreadDraftStore(persistence = null)
        val vm = PullRequestDetailViewModel(
            linkedTarget, previewClientWithOfflineMachine(), drafts, ownScope(), StandardTestDispatcher(testScheduler),
        )
        advanceUntilIdle()
        val key = "thread-review-6537"
        drafts.mutate(key) { it.copy(draftText = "my words") }
        vm.selectAgentEvent("explain", filePath = "one.kt")
        vm.selectAgentEvent("feedback", filePath = "two.kt")
        val text = drafts.get(key).draftText
        assertTrue(text, text.startsWith("my words"))
        assertFalse(text, "Explain this pull request" in text)
        assertTrue(text, "Address the actionable feedback" in text && "two.kt" in text)
        assertEquals("the pull request is named once", 2, text.split("https://").size)
        vm.selectAgentEvent("feedback", filePath = "two.kt")
        assertEquals("the same helper twice changes nothing", text, drafts.get(key).draftText)

        val otherScreen = PullRequestDetailViewModel(
            linkedTarget, previewClientWithOfflineMachine(), drafts, ownScope(), StandardTestDispatcher(testScheduler),
        )
        advanceUntilIdle()
        otherScreen.selectAgentEvent("feedback", filePath = "three.kt")
        assertEquals("another screen must not repeat the prompt", 2, drafts.get(key).draftText.split("Address the actionable feedback").size)
    }

    @Test
    fun p1_70_aLinkedThreadGetsThePromptUnderTheKeyItsScreenReads() = runTest {
        val preview = previewClientWithOfflineMachine()
        val client = object : GoatCoreClient by preview {
            // The live client's key (LiveGoatCoreClient.threadKey): machine and thread.
            override fun threadKey(environmentId: String, threadId: String): String = HostScopedThreadId.format(environmentId, threadId)
        }
        val drafts = ThreadDraftStore(persistence = null)
        val vm = PullRequestDetailViewModel(linkedTarget, client, drafts, ownScope(), StandardTestDispatcher(testScheduler))
        advanceUntilIdle()
        vm.runAgentTask(PullRequestAgentTask.EXPLAIN)
        val key = client.threadKey("host-mac-lan", "thread-review-6537")
        assertTrue("prompt lost: ${drafts.get(key).draftText}", drafts.get(key).draftText.contains("Explain this pull request"))
    }

    @Test
    fun p1_70_theToolbarWritesTheNewTaskDraftItOpens() {
        val client = previewClientWithOfflineMachine()
        withRoute(client, PullRequestRoutes.pullRequest(unlinkedTarget)) { screen ->
            screen.click("Work on PR")
            val drafts = ViewModelProvider(screen.activity)[NewTaskFlowHolder::class.java].store.all.value.values
            val draft = drafts.singleOrNull { "/pull/6550" in it.text }
            assertTrue("the new-task draft is empty: ${drafts.map { it.text }}", draft != null)
            assertEquals(NewTaskWorkspaceMode.WORKTREE, draft!!.workspaceMode)
            assertTrue(draft.pullRequestReference.orEmpty().endsWith("/6550"))
        }
    }

    // ---- P2-85: pairing write permission ----

    @Test
    fun p2_85_aReadOnlyPairingCannotWritePullRequests() = runTest {
        val bridge = FakeNativeClientBridge()
        val readOnly = JSONArray(listOf("orchestration:read", "diagnostics:read", "filesystem:read", "memory:read"))
        val client = liveClient(bridge, UnconfinedTestDispatcher(testScheduler), readOnly)
        bridge.emitCard(card(watching = null))
        val env = client.environment()
        assertFalse("source-control:write was not granted", env.canWriteSourceControl)
        assertFalse("orchestration:operate was not granted", env.canOperate)
        bridge.rpcResponder = { true to "{}" }
        val ref = PullRequestRef(ENV, "proj-goat", "goat-si/goat", 42)
        val result = client.runPullRequestAction(PullRequestActionInput(ref, PullRequestAction.CLOSE))
        assertTrue(result is CoreValueResult.Failure)
        assertTrue("a refused write must not reach the host", bridge.sentRpcs.none { it.method == "pull_request_run_action" })
        assertTrue("reading still works", client.invalidatePullRequests(ENV, ref) is CoreValueResult.Success)
    }

    @Test
    fun p2_85_standardAndLegacyPairingsKeepWriteAccess() = runTest {
        val granted = JSONArray(listOf("orchestration:read", "orchestration:operate", "source-control:write"))
        for (scopesJson in listOf(granted, null)) {
            val client = liveClient(FakeNativeClientBridge(), UnconfinedTestDispatcher(testScheduler), scopesJson)
            assertTrue(client.environment().canWriteSourceControl)
            assertTrue(client.environment().canOperate)
        }
    }

    @Test
    fun p2_85_theGrantedScopesDecideEachPermission() {
        val scopes = PullRequestPairingScopes()
        assertNull("nothing reported yet", scopes.grants(setOf(ENV), PullRequestPairingScopes.SOURCE_CONTROL_WRITE))
        scopes.acceptHello("""{"type":"phone_hello","environmentId":"$ENV","scopes":["orchestration:operate"]}""")
        assertEquals(false, scopes.grants(setOf("node-x", ENV), PullRequestPairingScopes.SOURCE_CONTROL_WRITE))
        assertEquals(true, scopes.grants(setOf(ENV), PullRequestPairingScopes.ORCHESTRATION_OPERATE))
        scopes.acceptHello("""{"type":"phone_hello","environmentId":"$ENV"}""")
        assertNull("an older host reports none", scopes.grants(setOf(ENV), PullRequestPairingScopes.SOURCE_CONTROL_WRITE))
    }

    @Test
    fun p2_85_aDecodedHelloLimitsWritesWithoutTheRoster() = runTest {
        val bridge = FakeNativeClientBridge()
        val client = liveClient(bridge, UnconfinedTestDispatcher(testScheduler))
        val frames = client.runtime.frames
        frames.hostFrameRouterOverride = { raw -> routed(raw) }
        bridge.emitInboundFrame(ENV, SOCKET, """{"type":"phone_hello","environmentId":"$ENV","scopes":["orchestration:read","orchestration:operate"]}""")
        assertFalse(client.environment().canWriteSourceControl)
        assertTrue(client.environment().canOperate)
    }

    private fun routed(raw: String) = RustNormalizedHostFrame(
        kindName = "", domainName = "", wireType = JSONObject(raw).getString("type"), subId = null, reqId = null, machineNodeId = null,
        machineName = null, threadId = null, itemId = null, botId = null, boardId = null, terminalId = null, cwd = null, sequence = null,
        epoch = null, ok = null, count = null, errorCode = null, errorMessage = null, hasReplayGap = false, requiresResync = false, rawJson = raw,
    )

    @Test
    fun p2_85_aReadOnlyConnectionOffersNoWriteControls() = runTest {
        val preview = previewClientWithOfflineMachine()
        val client = object : GoatCoreClient by preview {
            override suspend fun loadPullRequestEnvironments(): CoreValueResult<List<PullRequestEnvironment>> =
                CoreValueResult.Success((preview.loadPullRequestEnvironments() as CoreValueResult.Success).value.map { it.copy(canWriteSourceControl = false) })
        }
        val vm = PullRequestDetailViewModel(linkedTarget, client, ThreadDraftStore(persistence = null), ownScope(), StandardTestDispatcher(testScheduler))
        advanceUntilIdle()
        val state = vm.state.value
        assertTrue(state.connected && state.detail != null)
        assertTrue(PullRequestAction.entries.none(state::isActionAvailable))
        assertNull(state.stateAction)
        assertTrue(state.permissions.verdicts.isEmpty() && !state.permissions.canComment && !state.permissions.canReact)
        assertEquals(
            PullRequestPairingScopes.READ_ONLY_MESSAGE,
            PullRequestActionsLogic.mergeUnavailableReason(state.detail!!, state.permissions.canWrite, state.terminology),
        )
    }

    @Test
    fun p2_85_aConnectionWithoutItsHelloIsReadOnlyAndTheScreensFollowIt() = runTest {
        val bridge = FakeNativeClientBridge()
        val dispatcher = StandardTestDispatcher(testScheduler)
        val client = LiveGoatCoreClient(penChannel = PenChannel.DEV, bridge = bridge, ioDispatcher = UnconfinedTestDispatcher(testScheduler))
        openSocket(bridge)
        assertFalse("nothing was granted yet", client.environment().canWriteSourceControl)
        bridge.rpcResponder = { rpc -> true to (if (rpc.method == "pull_request_list") LIST_ANSWER else "{}") }
        val list = PullRequestListStateHolder(client, InMemoryPullRequestListPreferencesStore(), ownScope(), dispatcher, null)
        list.start()
        val detail = PullRequestDetailViewModel(
            PullRequestTarget(ENV, "proj-goat", "goat-si/goat", 42), client, ThreadDraftStore(persistence = null), ownScope(), dispatcher,
        )
        advanceUntilIdle()
        assertEquals(false, detail.state.value.environment?.canWriteSourceControl)

        bridge.emitInboundFrame(ENV, SOCKET, """{"type":"phone_hello","environmentId":"$ENV","label":"Studio"}""")
        advanceUntilIdle()
        assertTrue(client.environment().canWriteSourceControl)
        assertEquals("the open screen must follow the hello", true, detail.state.value.environment?.canWriteSourceControl)
        assertTrue(list.environmentsForTest().single { it.id == ENV }.canWriteSourceControl)
    }

    @Test
    fun p2_85_aMachineThatNeverSaysHelloDelaysTheListOnlyOnce() = runTest {
        val bridge = FakeNativeClientBridge()
        val client = LiveGoatCoreClient(penChannel = PenChannel.DEV, bridge = bridge, ioDispatcher = UnconfinedTestDispatcher(testScheduler))
        openSocket(bridge)
        client.environment()
        val afterFirst = testScheduler.currentTime
        assertTrue("the first read waits for the hello", afterFirst > 0)
        assertFalse(client.environment().canWriteSourceControl)
        assertEquals("the next read must not wait again", afterFirst, testScheduler.currentTime)
    }

    /** The list keeps its machines private; its row actions read them. */
    private fun PullRequestListStateHolder.environmentsForTest(): List<PullRequestEnvironment> =
        PullRequestListStateHolder::class.java.getDeclaredField("environments").apply { isAccessible = true }.get(this)
            .let { value -> (value as List<*>).map { it as PullRequestEnvironment } }

    private suspend fun LiveGoatCoreClient.environment(): PullRequestEnvironment =
        (loadPullRequestEnvironments() as CoreValueResult.Success).value.single { it.id == ENV }

    // ---- P2-40: offline list ----

    @Test
    fun p2_40_theListStaysReadableAfterItsMachineGoesOffline() {
        val online = previewClientWithOfflineMachine()
        withRoute(online, GoatRoute.PullRequests) { screen ->
            assertTrue("rows missing: ${screen.texts()}", screen.awaitText("#6537"))
            val saved = java.io.File(screen.activity.noBackupFilesDir, "pull-request-lists")
            assertTrue("the list was not saved", screen.await { saved.listFiles().orEmpty().any { it.extension == "json" } })
        }
        val offline = OfflineClient(previewClientWithOfflineMachine())
        withRoute(offline, GoatRoute.PullRequests) { screen ->
            assertTrue("saved rows missing: ${screen.texts()}", screen.awaitText("#6537"))
        }
    }

    private val listInput = PullRequestListInput(state = PullRequestListState.OPEN, limit = 50)

    private suspend fun previewPage(): PullRequestListResult =
        (previewClientWithOfflineMachine().listPullRequests("host-mac-lan", listInput) as CoreValueResult.Success).value

    @Test
    fun p2_40_aSavedPageComesBackWholeAndOnlyForItsMachineAndInput() = runTest {
        val dir = tempDir()
        var now = 1_000L
        val cache = PullRequestListDiskCache(dir, UnconfinedTestDispatcher(testScheduler)) { now }
        val page = previewPage()
        assertTrue(page.entries.isNotEmpty())
        assertTrue(cache.save("host-mac-lan", listInput, page.copy(truncated = true, nextCursors = mapOf("p" to "c"))))
        assertEquals("cursors stay behind, the rest is exact", page, cache.load("host-mac-lan", listInput))
        assertNull(cache.load("other", listInput))
        assertNull(cache.load("host-mac-lan", listInput.copy(query = "x")))

        assertFalse("no viewer and no rows is not an answer", cache.save("host-mac-lan", listInput, PullRequestListResult(emptyMap(), emptyList(), emptyList(), emptyList(), false, emptyMap())))
        assertEquals(page, cache.load("host-mac-lan", listInput))

        now += PullRequestListDiskCache.MAX_AGE_MS + 1
        assertNull("an old list is not shown", cache.load("host-mac-lan", listInput))
        now = 1_000L
        cache.save("other", listInput, page)
        cache.forget("host-mac-lan")
        assertNull(cache.load("host-mac-lan", listInput))
        assertEquals(page, cache.load("other", listInput))
        dir.listFiles()!!.forEach { it.writeText("{") }
        assertNull("a damaged file reads as nothing saved", cache.load("other", listInput))
    }

    @Test
    fun p2_40_theCacheStaysSmall() = runTest {
        val dir = tempDir()
        val cache = PullRequestListDiskCache(dir, UnconfinedTestDispatcher(testScheduler))
        val page = previewPage()
        repeat(PullRequestListDiskCache.MAX_FILES + 5) { cache.save("host-mac-lan", listInput.copy(query = "q$it"), page) }
        assertEquals(PullRequestListDiskCache.MAX_FILES, dir.listFiles()!!.size)
    }

    @Test
    fun p2_40_aFailedReadKeepsSavedRowsAndARefusedOneRemovesThem() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val preview = previewClientWithOfflineMachine()
        val cache = PullRequestListDiskCache(tempDir(), dispatcher)
        suspend fun entriesWith(client: GoatCoreClient): PullRequestListUiState {
            val holder = PullRequestListStateHolder(client, InMemoryPullRequestListPreferencesStore(), ownScope(), dispatcher, cache)
            holder.start()
            advanceUntilIdle()
            return holder.uiState.value
        }
        fun failing(message: String) = object : GoatCoreClient by preview {
            override suspend fun listPullRequests(environmentId: String, input: PullRequestListInput): CoreValueResult<PullRequestListResult> =
                CoreValueResult.Failure(message)
        }
        val live = entriesWith(preview).entries.map { it.entry.number }
        assertTrue(live.isNotEmpty())

        val failed = entriesWith(failing("GitHub is down"))
        assertEquals(live, failed.entries.map { it.entry.number })
        assertTrue("the failure still shows", failed.errorMessages.any { "GitHub is down" in it })
        assertFalse(failed.isPending)

        assertTrue(entriesWith(failing("this command is not allowed on a phone connection")).entries.isEmpty())
        assertTrue("the refused machine's rows are gone from disk", entriesWith(OfflineClient(preview)).entries.isEmpty())
    }

    @Test
    fun p2_40_removingAMachineDeletesItsSavedLists() = runTest {
        val bridge = FakeNativeClientBridge()
        val store = MapSecretStore()
        store.putString("goat.native.paired-hosts.v1", PairingHostPersistence.encodePersistedHosts(listOf(pairedHost(ENV), pairedHost("env-other"))))
        val client = liveClient(bridge, UnconfinedTestDispatcher(testScheduler), secretStore = store)
        bridge.rpcResponder = { rpc -> true to (if (rpc.method == "pull_request_list") LIST_ANSWER else "{}") }
        val context = RuntimeEnvironment.getApplication()
        PullRequestListDiskCache.attach(client, context)
        val dir = java.io.File(context.noBackupFilesDir, "pull-request-lists")
        val holder = PullRequestListStateHolder(
            client, InMemoryPullRequestListPreferencesStore(), ownScope(), StandardTestDispatcher(testScheduler),
        )
        holder.start()
        advanceUntilIdle()
        assertTrue("no rows", awaitDisk { advanceUntilIdle(); holder.uiState.value.entries.map { it.entry.number } == listOf(42) })
        assertTrue("the list was not saved", awaitDisk { dir.listFiles().orEmpty().any { it.extension == "json" } })
        client.removeHost("env-other")
        advanceUntilIdle()
        assertTrue("another machine's lists stay", dir.listFiles().orEmpty().any { it.extension == "json" })
        client.removeHost(ENV)
        advanceUntilIdle()
        assertTrue("lists of a removed machine stay on disk", awaitDisk { dir.listFiles().orEmpty().isEmpty() })
    }

    /** The app's cache writes on a real thread; this polls it (bounded). */
    private fun awaitDisk(condition: () -> Boolean): Boolean {
        repeat(100) {
            if (condition()) return true
            Thread.sleep(20) // discipline-allow: test-fixed-sleep bounded poll for real disk IO
        }
        return condition()
    }

    private fun pairedHost(id: String) = PersistedPairedHost(
        environmentId = id, label = id, nodeId = "NODE_$id", remoteNoisePubB64 = "ZmFrZS1ub2lzZS1wdWI=", deviceId = "phone-1",
        relays = emptyList(), direct = emptyList(), routeKind = ConnectionRouteKind.PEN_RELAY,
    )

    private class MapSecretStore : SecureSecretStore {
        private val values = mutableMapOf<String, String>()
        override fun getString(key: String): String? = values[key]
        override fun putString(key: String, value: String): Boolean { values[key] = value; return true }
        override fun remove(key: String): Boolean { values.remove(key); return true }
        override fun contains(key: String): Boolean = key in values
    }

    @Test
    fun p2_40_aWriteNeverBringsBackTheSavedRowsOfAConnectedMachine() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val preview = previewClientWithOfflineMachine()
        var failing = false
        val client = object : GoatCoreClient by preview {
            override suspend fun listPullRequests(environmentId: String, input: PullRequestListInput): CoreValueResult<PullRequestListResult> =
                if (failing) CoreValueResult.Failure("GitHub is down") else preview.listPullRequests(environmentId, input)
        }
        val holder = PullRequestListStateHolder(
            client, InMemoryPullRequestListPreferencesStore(), ownScope(), dispatcher, PullRequestListDiskCache(tempDir(), dispatcher),
        )
        holder.start()
        advanceUntilIdle()
        assertTrue(holder.uiState.value.entries.isNotEmpty())
        failing = true
        PullRequestRefreshSignals.changed(linkedTarget)
        advanceUntilIdle()
        assertTrue("rows from before the write came back", holder.uiState.value.entries.isEmpty())
    }

    private fun tempDir(): java.io.File = java.nio.file.Files.createTempDirectory("a10-pr-lists").toFile().also { tempDirs += it }

    /** Every machine is offline: environments are listed, and every list read fails. */
    private class OfflineClient(private val base: GoatCoreClient) : GoatCoreClient by base {
        private val offlineWorkspace = MutableStateFlow(
            base.workspace.value.let { ws -> ws.copy(hosts = ws.hosts.map { it.copy(isOnline = false) }) },
        )
        override val workspace: StateFlow<WorkspaceSnapshot> get() = offlineWorkspace
        override suspend fun loadPullRequestEnvironments(): CoreValueResult<List<PullRequestEnvironment>> =
            when (val res = base.loadPullRequestEnvironments()) {
                is CoreValueResult.Success -> CoreValueResult.Success(res.value.map { it.copy(connected = false) })
                is CoreValueResult.Failure -> res
            }
    }

    // ---- P2-86: single-file toolbar ----

    @Test
    fun p2_86_theFileScreenOffersTheLinkedThreadAndHelpers() {
        val client = previewClientWithOfflineMachine()
        withRoute(client, PullRequestRoutes.file(linkedTarget, "")) { screen ->
            assertTrue("no thread link: ${screen.texts()}", screen.texts().any { it == "Continue thread" })
            assertTrue("no helpers: ${screen.texts()}", "PR agent actions" in screen.texts())
            screen.click("Continue thread")
            val opened = screen.navigator.stack.last().route as GoatRoute.Thread
            assertEquals("thread-review-6537", opened.threadRef?.threadId)
        }
    }

    @Test
    fun p2_86_theFileScreenNamesItsFileInTheNewThreadDraft() {
        withRoute(previewClientWithOfflineMachine(), PullRequestRoutes.file(unlinkedTarget, "")) { screen ->
            screen.click("Work on PR")
            val opened = (screen.navigator.stack.last().route as GoatRoute.Thread).target as GoatThreadTarget.Draft
            val draft = ViewModelProvider(screen.activity)[NewTaskFlowHolder::class.java].store.get(opened.draft.requestId).text
            assertTrue(draft, draft.startsWith("https://") && "File: \"" in draft)
        }
    }

    @Test
    fun p2_86_theFileScreenKeepsItsButtonsWhenTheHelpersCannotLoad() {
        val preview = previewClientWithOfflineMachine()
        var reads = 0
        val client = object : GoatCoreClient by preview {
            override suspend fun loadPullRequestDetail(ref: PullRequestRef): CoreValueResult<PullRequestDetail> =
                if (reads++ == 0) CoreValueResult.Failure("rate limited") else preview.loadPullRequestDetail(ref)
        }
        withRoute(client, PullRequestRoutes.file(linkedTarget, "")) { screen ->
            assertTrue("the diff and the helpers each read the pull request", reads > 1)
            assertTrue("no files button: ${screen.texts()}", "Changed files" in screen.texts())
            assertFalse("Continue thread" in screen.texts())
        }
    }

    // ---- Route harness ----

    private class Screen(val activity: MainActivity, val navigator: GoatNavigator, val drafts: ThreadDraftStore) {
        fun idle() = shadowOf(Looper.getMainLooper()).idleFor(Duration.ofSeconds(2))

        /** Disk work runs on a real thread, so this polls (bounded) instead of trusting one idle pass. */
        fun await(condition: () -> Boolean): Boolean {
            repeat(100) {
                if (condition()) return true
                Thread.sleep(20) // discipline-allow: test-fixed-sleep bounded poll for real disk IO
                shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(32))
            }
            return condition()
        }

        fun awaitText(part: String): Boolean = await { texts().any { part in it } }

        /** Robolectric does not always run the layout pass that composes new lazy list rows, so ask for it. */
        @OptIn(androidx.compose.ui.ExperimentalComposeUiApi::class)
        private fun nodes(): List<SemanticsNode> = rootViews().flatMap(::composeRoots)
            .onEach { it.measureAndLayoutForTest() }
            .flatMap { it.semanticsOwner.getAllSemanticsNodes(mergingEnabled = false) }

        private fun labels(node: SemanticsNode): List<String> =
            node.config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text } +
                node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty()

        fun texts(): List<String> = nodes().flatMap(::labels)

        fun click(label: String) {
            val node = nodes().firstOrNull { label in labels(it) } ?: error("No '$label' in ${texts()}")
            val clickable = generateSequence(node) { it.parent }.firstOrNull { it.config.getOrNull(SemanticsActions.OnClick) != null }
                ?: error("'$label' is not clickable")
            assertFalse("'$label' is disabled", clickable.config.contains(SemanticsProperties.Disabled))
            clickable.config[SemanticsActions.OnClick].action!!.invoke()
            idle()
        }

        private fun composeRoots(view: View): List<RootForTest> = buildList {
            if (view is RootForTest) add(view)
            if (view is ViewGroup) for (i in 0 until view.childCount) addAll(composeRoots(view.getChildAt(i)))
        }

        private fun rootViews(): List<View> {
            val global = Class.forName("android.view.WindowManagerGlobal")
            val instance = global.getMethod("getInstance").invoke(null)
            val field = global.getDeclaredField("mViews").apply { isAccessible = true }
            @Suppress("UNCHECKED_CAST")
            return (field.get(instance) as List<View>).filter { it.isAttachedToWindow }
        }
    }

    private fun withRoute(client: GoatCoreClient, route: GoatRoute, block: (Screen) -> Unit) {
        Dispatchers.resetMain()
        val drafts = ThreadDraftStore(persistence = null)
        val registry = GoatDestinationRegistry().apply {
            registerPullRequestDestinations(client, drafts)
            register(GoatRouteName.Thread) { _ -> }
        }
        val navigator = GoatNavigator(GoatNavigationState(), registry)
        val controller = Robolectric.buildActivity(MainActivity::class.java).setup()
        val activity = controller.get()
        val screen = Screen(activity, navigator, drafts)
        try {
            val content: @Composable () -> Unit = { registry.Content(route) }
            activity.setContent {
                GoatNativeTheme(darkTheme = false) {
                    CompositionLocalProvider(LocalGoatNavigator provides navigator) { content() }
                }
            }
            screen.idle()
            block(screen)
        } finally {
            controller.pause().stop().destroy()
            screen.idle()
        }
    }

    private companion object {
        const val ENV = "env-hub-1"
        const val SOCKET = "pen-env-hub-1-1"
        const val LIST_ANSWER = """{"viewer":"jun","host":"github.com","entries":[{"number":42,"title":"Fix cache","repository":"goat-si/goat",
            "host":"github.com","provider":"github","url":"https://github.com/goat-si/goat/pull/42","state":"open"}]}"""
    }
}
