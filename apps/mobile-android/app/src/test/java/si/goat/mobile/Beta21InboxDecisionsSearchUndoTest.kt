package si.goat.mobile

import android.content.Context
import androidx.activity.ComponentActivity
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.platform.LocalContext
import androidx.lifecycle.ViewModelProvider
import androidx.test.core.app.ApplicationProvider
import java.io.ByteArrayOutputStream
import java.util.Locale
import java.util.zip.ZipEntry
import java.util.zip.ZipOutputStream
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.core.media.HostMediaPayload
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.PaletteProject
import si.goat.mobile.core.models.ThreadMessageSearchMatch
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.HostLiveFeatureFrameBus
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.inbox.InboxDecisionOption
import si.goat.mobile.features.inbox.InboxHandoffAction
import si.goat.mobile.features.inbox.InboxHandoffHuman
import si.goat.mobile.features.inbox.InboxQuestion
import si.goat.mobile.features.inbox.InboxQuestionAnswer
import si.goat.mobile.features.inbox.InboxQueueClient
import si.goat.mobile.features.inbox.InboxQueueItem
import si.goat.mobile.features.inbox.InboxQueueKind
import si.goat.mobile.features.inbox.InboxQueueSnapshot
import si.goat.mobile.features.inbox.InboxQueueViewModel
import si.goat.mobile.features.inbox.InboxRequestRef
import si.goat.mobile.features.inbox.InboxResponseCapability
import si.goat.mobile.features.inbox.InboxScreen
import si.goat.mobile.features.inbox.InboxSecretReply
import si.goat.mobile.features.inbox.registerInboxDestinations
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.liveview.overlay.LiveWave11FThreadServices
import si.goat.mobile.features.richcontent.registerRichContentDestinations
import si.goat.mobile.features.settings.SettingsProjectGrouping
import si.goat.mobile.features.threads.ComposerFileAttachmentCapability
import si.goat.mobile.features.threads.PendingThreadDraft
import si.goat.mobile.features.threads.ThreadExtendedActionsClient
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.features.threads.ThreadsIndexPageRequest
import si.goat.mobile.features.threads.ThreadsListActionsClient
import si.goat.mobile.features.threads.ThreadsListClient
import si.goat.mobile.features.threads.find.HistorySearchController
import si.goat.mobile.features.threads.find.HistorySearchRequest
import si.goat.mobile.features.threads.find.HistorySearchScope
import si.goat.mobile.features.threads.find.HistorySearchStatus
import si.goat.mobile.features.threads.list.ComposeTestScreen as Screen
import si.goat.mobile.features.threads.list.ManualUnreadThreads
import si.goat.mobile.features.threads.list.ThreadHostAccessStore
import si.goat.mobile.features.threads.list.ThreadListV2Entry
import si.goat.mobile.features.threads.list.ThreadRowAction
import si.goat.mobile.features.threads.list.ThreadsRowActionsController
import si.goat.mobile.features.threads.list.ThreadsScreen
import si.goat.mobile.features.threads.list.ThreadsViewModel
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.navigation.WorkspaceTabViewModelsHolder
import si.goat.mobile.navigation.open
import si.goat.mobile.preview.PreviewGoatCoreClient

/** Beta .21 lane A8: Inbox and Decisions parity, undo after delete, snooze presets, project grouping, ZIP to chat, history errors. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], qualifiers = "en-w411dp-h891dp-xhdpi", application = android.app.Application::class)
class Beta21InboxDecisionsSearchUndoTest {
    private lateinit var originalLocale: Locale
    private val context: Context get() = ApplicationProvider.getApplicationContext()

    @Before
    fun setUp() {
        originalLocale = Locale.getDefault()
        Locale.setDefault(Locale.US)
        resetStores()
    }

    @After
    fun tearDown() {
        Locale.setDefault(originalLocale)
        resetStores()
    }

    private fun resetStores() {
        ThreadHostAccessStore.clearForTesting()
        ManualUnreadThreads.resetForTesting()
        HostLiveFeatureFrameBus.clearForTesting()
        settingsPrefs().edit().clear().commit()
    }

    // ---- helpers ----

    private data class RpcCall(val environmentId: String?, val method: String, val params: JSONObject)

    /** A live-shaped client with its own workspace, inbox queue and thread cards. */
    private class Client(
        private val base: PreviewGoatCoreClient = PreviewGoatCoreClient(),
        items: List<InboxQueueItem> = emptyList(),
        hosts: List<HostConnectionSummary> = listOf(host("env_1", "Studio"), host("env_2", "Laptop")),
        threads: List<ThreadSummary> = emptyList(),
        metadata: List<ThreadListItemMetadata> = emptyList(),
        private val projects: List<PaletteProject> = emptyList(),
        private val attachment: HostMediaPayload? = null,
        private val reply: (RpcCall) -> CoreValueResult<String> = { CoreValueResult.Success("{}") },
    ) : GoatCoreClient by base, InboxQueueClient, ThreadsListClient by base, ThreadsListActionsClient by base,
        ThreadExtendedActionsClient, LiveViewHostRpc {
        override val workspace = MutableStateFlow(
            base.workspace.value.copy(hosts = hosts, threads = threads, inboxItems = emptyList(), isLoading = false, isOffline = false),
        )
        override val inboxQueue = MutableStateFlow(InboxQueueSnapshot(items = items))
        override val threadsListMetadata: StateFlow<Map<String, ThreadListItemMetadata>> = MutableStateFlow(metadata.associateBy { it.threadId })
        override val pendingThreadDrafts: StateFlow<List<PendingThreadDraft>> = MutableStateFlow(emptyList())
        val rpcCalls = mutableListOf<RpcCall>()
        val sideChats = mutableListOf<Pair<String, String?>>()
        val messages = mutableListOf<Pair<String, String>>()
        val answers = mutableListOf<Pair<String, Map<String, InboxQuestionAnswer>>>()
        val deleted = mutableListOf<String>()
        var refreshes = 0
        var sideChatResult: Pair<CoreActionResult, String?> = CoreActionResult.Accepted to "env_1::side_1"
        var openSideChat: CoreValueResult<String?> = CoreValueResult.Success(null)
        var decisionResult: CoreActionResult = CoreActionResult.Accepted
        var secretResult: CoreActionResult = CoreActionResult.Accepted
        var handoffResult: CoreActionResult = CoreActionResult.Accepted
        val indexRequests = mutableListOf<ThreadsIndexPageRequest>()

        override fun threadKey(environmentId: String, threadId: String) = "$environmentId::${threadId.substringAfter("::")}"
        override suspend fun loadPaletteProjects(): CoreValueResult<List<PaletteProject>> = CoreValueResult.Success(projects)
        override suspend fun refreshWorkspace(): CoreActionResult = CoreActionResult.Accepted.also { refreshes++ }
        override suspend fun sendMessage(threadId: String, text: String): CoreActionResult = CoreActionResult.Accepted.also { messages += threadId to text }
        override suspend fun createSideChat(threadId: String, prompt: String?) = sideChatResult.also { sideChats += threadId to prompt }
        override suspend fun resumableSideChat(threadId: String) = openSideChat
        override suspend fun deleteThread(threadId: String): CoreActionResult = CoreActionResult.Accepted.also { deleted += threadId }
        override suspend fun respondInboxApproval(ref: InboxRequestRef, decision: String): CoreActionResult = CoreActionResult.Accepted
        override suspend fun answerInboxQuestions(ref: InboxRequestRef, answers: Map<String, InboxQuestionAnswer>): CoreActionResult =
            CoreActionResult.Accepted.also { this.answers += ref.requestId to answers }
        override suspend fun answerInboxDecision(ref: InboxRequestRef, optionId: String): CoreActionResult = decisionResult
        override suspend fun answerInboxSecret(ref: InboxRequestRef, answer: InboxSecretReply): CoreActionResult = secretResult
        override suspend fun respondInboxHandoff(ref: InboxRequestRef, action: InboxHandoffAction): CoreActionResult = handoffResult
        override suspend fun openInboxHandoff(ref: InboxRequestRef): CoreValueResult<InboxHandoffHuman> =
            (handoffResult as CoreActionResult.Rejected).let { CoreValueResult.Failure(it.message, errorCode = it.reason) }
        override suspend fun loadThreadsIndexPage(request: ThreadsIndexPageRequest) = base.loadThreadsIndexPage(request).also { indexRequests += request }
        override suspend fun getComposerFileAttachmentCapability(environmentId: String) =
            CoreValueResult.Success(ComposerFileAttachmentCapability(supported = true))
        override suspend fun loadThreadAttachment(environmentId: String, threadId: String?, attachmentId: String): HostCallResult<HostMediaPayload> =
            HostCallResult.Success(requireNotNull(attachment))
        override suspend fun performLiveViewRpc(environmentId: String?, method: String, params: JSONObject, clientRequestId: String?) =
            RpcCall(environmentId, method, JSONObject(params.toString())).also { rpcCalls += it }.let(reply)
        override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) = Unit
    }

    private companion object {
        /** What the live client makes of the host's `remote_outdated` refusal: its code and message, without the reason. */
        val OUTDATED = CoreActionResult.Rejected("Update GOAT 2 on Laptop", reason = "failed_precondition")

        fun host(id: String, name: String, online: Boolean = true) =
            HostConnectionSummary(id, name, ConnectionRouteKind.PEN_RELAY, "$name.local", isActive = id == "env_1", isOnline = online)
    }

    private fun question(id: String, env: String = "env_1", thread: String = "thr_1", title: String = "Which port?", threadTitle: String = "Fix the build") =
        InboxQueueItem(
            id = id, kind = InboxQueueKind.QUESTION, machineId = env, machineLabel = if (env == "env_1") "Studio" else "Laptop",
            threadTitle = threadTitle, title = title, environmentId = env, requestId = "req-$id", threadId = thread,
            questions = listOf(InboxQuestion("q1", title)), canOperate = true, responseCapability = InboxResponseCapability.LIVE,
        )

    private fun decision(id: String, title: String, env: String = "env_1", thread: String = "thr_9") = InboxQueueItem(
        id = id, kind = InboxQueueKind.DECISION, machineId = env, machineLabel = if (env == "env_1") "Studio" else "Laptop",
        threadTitle = "Release", title = title, environmentId = env, requestId = "req-$id", threadId = thread, canOperate = true,
        decisionOptions = listOf(InboxDecisionOption("yes", "Yes"), InboxDecisionOption("no", "No")), decisionRecommended = "yes",
        responseCapability = InboxResponseCapability.LIVE, detail = "Cut the release tonight",
    )

    private fun thread(id: String, env: String, title: String, updated: Long = 1_000L, root: String? = null, project: String = "app") = ThreadSummary(
        id = "$env::$id", title = title, projectName = project, environmentName = env, updatedRelativeLabel = "1m",
        environmentId = env, updatedEpochMs = updated, workspaceRoot = root,
    )

    private fun navigatorFor(client: Client): GoatNavigator {
        val registry = GoatDestinationRegistry().apply {
            registerInboxDestinations(client)
            register(GoatRouteName.Thread) {}
            register(GoatRouteName.GoatBot) {}
            register(GoatRouteName.Settings) {}
            register(GoatRouteName.SettingsEnvironments) {}
            register(GoatRouteName.SettingsEnvironmentDetail) {}
        }
        return GoatNavigator(GoatNavigationState(), registry)
    }

    /** Draws whatever route is on top, as the app's shell does. */
    private fun shell(navigator: GoatNavigator, root: @Composable () -> Unit = {}): Screen = Screen {
        CompositionLocalProvider(LocalGoatNavigator provides navigator) {
            val top = navigator.topRoute
            if (top == null) root() else navigator.registry.Content(top)
        }
    }

    private fun decisions(client: Client, navigator: GoatNavigator = navigatorFor(client)): Screen {
        if (navigator.stack.isEmpty()) navigator.navigate(GoatRoute.Decisions)
        return shell(navigator)
    }

    private fun existing(env: String, id: String) = GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef(env, id)))

    private fun settingsPrefs() = context.getSharedPreferences("goat2_settings_local_prefs", Context.MODE_PRIVATE)

    private fun hello(env: String) = ThreadHostAccessStore.acceptFrame(
        env, JSONObject().put("type", "phone_hello").put("scopes", JSONArray(listOf("orchestration:operate"))),
    )

    private fun hostStatus(env: String, softDelete: Boolean) = ThreadHostAccessStore.acceptFrame(
        env, JSONObject().put("type", "host_status").put("softDeleteReceipts", softDelete),
    )

    // ---- P2-04: /side typed as an answer ----

    @Test
    fun sideTypedAsAnAnswerOpensTheSideChatAndLeavesTheQuestionPending() {
        for (command in listOf("/side why this port?", "/btw why this port?")) {
            val client = Client(items = listOf(question("a")))
            val navigator = navigatorFor(client)
            decisions(client, navigator).use { screen ->
                screen.type(command)
                screen.tap("Submit answers")
                assertEquals("The command must not reach the host as an answer", emptyList<Any>(), client.answers)
                assertEquals(listOf("env_1::thr_1" to "why this port?"), client.sideChats)
                assertEquals(existing("env_1", "side_1"), navigator.topRoute)
            }
        }
    }

    @Test
    fun plainSideReopensTheSideChatTheThreadHas() {
        val client = Client(items = listOf(question("a")))
        client.openSideChat = CoreValueResult.Success("env_1::open")
        val navigator = navigatorFor(client)
        decisions(client, navigator).use { screen ->
            screen.type("/side")
            screen.tap("Submit answers")
            assertTrue(client.sideChats.isEmpty() && client.answers.isEmpty())
            assertEquals(existing("env_1", "open"), navigator.topRoute)
        }
    }

    @Test
    fun withoutKnowingTheSideChatsOfTheThreadNoneIsStarted() {
        val client = Client(items = listOf(question("a")))
        client.openSideChat = CoreValueResult.Failure("Host is not connected.", isUnavailable = true)
        val navigator = navigatorFor(client)
        decisions(client, navigator).use { screen ->
            screen.type("/side")
            screen.tap("Submit answers")
            screen.awaitText("Host is not connected.")
            assertTrue(client.sideChats.isEmpty() && client.answers.isEmpty())
            assertEquals(GoatRouteName.Decisions, navigator.topRoute?.name)
        }
    }

    @Test
    fun aRefusedSideChatKeepsTheTypedCommandAndSaysWhy() {
        val client = Client(items = listOf(question("a")))
        client.sideChatResult = CoreActionResult.Rejected("Side chats are off on this host.") to null
        val navigator = navigatorFor(client)
        decisions(client, navigator).use { screen ->
            screen.type("/side hello")
            screen.tap("Submit answers")
            screen.awaitText("Side chats are off on this host.")
            assertTrue(client.answers.isEmpty())
            assertEquals(GoatRouteName.Decisions, navigator.topRoute?.name)
        }
    }

    @Test
    fun ordinaryAnswersAndAnswersInsideASideChatAreStillSent() {
        val client = Client(items = listOf(question("a")))
        decisions(client).use { screen ->
            screen.type("/sidecar on 8080")
            screen.tap("Submit answers")
            assertEquals(mapOf("q1" to InboxQuestionAnswer.Single("/sidecar on 8080")), client.answers.single().second)
        }
        val inside = Client(
            items = listOf(question("a")), threads = listOf(thread("thr_1", "env_1", "Side 1")),
            metadata = listOf(ThreadListItemMetadata("env_1::thr_1", "env_1", isSideChat = true, sideChatOfThreadId = "main")),
        )
        decisions(inside).use { screen ->
            screen.type("/side nested")
            screen.tap("Submit answers")
            assertTrue(inside.sideChats.isEmpty())
            assertEquals(1, inside.answers.size)
        }
    }

    // ---- P2-05: decision links ----

    @Test
    fun aDecisionLinkFocusesItsRequestAndOpensItsThread() {
        val client = Client(items = listOf(question("a"), decision("b", "Ship the release?")))
        val navigator = navigatorFor(client)
        assertTrue(navigator.open("goat2://decisions?requestId=req-b&environmentId=env_1&threadId=thr_9"))
        decisions(client, navigator).use { screen ->
            screen.awaitText("Ship the release?")
            screen.awaitText("From your notification")
            assertFalse(screen.texts().contains("Which port?"))
            screen.tap("Go to thread")
            assertEquals(existing("env_1", "thr_9"), navigator.topRoute)
        }
    }

    @Test
    fun aLinkToAnAnsweredRequestSaysSoAndStillOffersTheTask() {
        val client = Client(items = listOf(question("a")))
        val navigator = navigatorFor(client)
        assertTrue(navigator.open("goat2://decisions?requestId=gone&environmentId=env_1&threadId=thr_9"))
        decisions(client, navigator).use { screen ->
            screen.awaitText("This request is no longer pending or its computer is unavailable.")
            screen.awaitText("Which port?")
            screen.tap("Open the task")
            assertEquals(existing("env_1", "thr_9"), navigator.topRoute)
        }
    }

    @Test
    fun aRequestThatArrivesAfterTheLinkIsFocusedOnceAndCanBeSkipped() {
        val client = Client(items = listOf(question("a")))
        val navigator = navigatorFor(client)
        navigator.open("goat2://decisions?requestId=req-b")
        decisions(client, navigator).use { screen ->
            client.inboxQueue.value = InboxQueueSnapshot(items = listOf(question("a"), decision("b", "Ship the release?")))
            screen.awaitText("Ship the release?")
            screen.tap("Skip")
            screen.awaitText("Which port?")
            assertFalse(screen.texts().contains("From your notification"))
        }
    }

    // ---- P2-06: older approvals, outdated machines, thread errors ----

    @Test
    fun approvalsTheInboxDoesNotListAreCountedOnceTheyAreOld() {
        val now = System.currentTimeMillis()
        fun client(updated: Long) = Client(
            items = listOf(question("a")),
            threads = listOf(thread("thr_1", "env_1", "Fix the build", updated), thread("thr_2", "env_1", "Deploy docs", updated)),
            metadata = listOf(
                ThreadListItemMetadata("env_1::thr_1", "env_1", status = ThreadListStatus.APPROVAL),
                ThreadListItemMetadata("env_1::thr_2", "env_1", status = ThreadListStatus.APPROVAL),
            ),
        )
        val old = client(now - 60 * 60_000L)
        val navigator = navigatorFor(old)
        decisions(old, navigator).use { screen ->
            screen.awaitText("1 older approval is not listed here")
            screen.awaitText("Deploy docs")
            screen.tap("Open thread")
            assertEquals(existing("env_1", "thr_2"), navigator.topRoute)
        }
        decisions(client(now)).use { screen -> assertFalse(screen.texts().any { it.contains("older approval") }) }
    }

    @Test
    fun threadsTheHostCouldNotReadGetTheirOwnRowsAndARetry() {
        val client = Client(threads = listOf(thread("thr_7", "env_1", "Broken log")))
        hello("env_1")
        fun inbox(unreadable: JSONObject?) = HostLiveFeatureFrameBus.dispatch(
            "env_1", JSONObject().put("type", "inbox").put("items", JSONArray()).apply { unreadable?.let { put("unreadable", it) } },
        )
        inbox(JSONObject().put("threadIds", JSONArray(listOf("thr_7"))).put("total", 3))
        val navigator = navigatorFor(client)
        decisions(client, navigator).use { screen ->
            screen.awaitText("Some decisions could not be loaded.")
            screen.awaitText("Broken log")
            screen.awaitText("2 more threads")
            assertFalse(screen.texts().contains("No pending thread requests"))
            screen.tap("Retry")
            assertEquals(1, client.refreshes)
            inbox(null)
            screen.settle()
            assertFalse(screen.texts().contains("Broken log"))
            screen.awaitText("No pending thread requests")
        }
    }

    @Test
    fun anOutdatedMachineIsNamedWithAWayToUpdateAndCheckAgain() {
        val client = Client(items = listOf(decision("b", "Ship the release?", env = "env_2"), question("a")))
        client.decisionResult = OUTDATED
        val navigator = navigatorFor(client)
        decisions(client, navigator).use { screen ->
            screen.tap("Submit decision")
            screen.awaitText("Machine settings")
            screen.tap("Check again")
            assertEquals(1, client.refreshes)
            assertFalse(screen.texts().any { it.contains("Update GOAT 2 on Laptop") })
            screen.tap("Submit decision")
            screen.tap("Machine settings")
            assertEquals(GoatRoute.SettingsEnvironmentDetail("env_2"), navigator.topRoute)
        }
    }

    @Test
    fun secretAndHandoffRefusalsFromAnOutdatedMachineAreRecognised() = runTest(UnconfinedTestDispatcher()) {
        val secret = question("s").copy(kind = InboxQueueKind.SECRET, secretCanAnswer = true, questions = emptyList())
        val handoff = question("h").copy(kind = InboxQueueKind.HANDOFF, handoffActions = setOf(InboxHandoffAction.OPENED), questions = emptyList())
        val client = Client(items = listOf(secret, handoff)).apply { secretResult = OUTDATED; handoffResult = OUTDATED }
        val actions = InboxQueueViewModel(client, backgroundScope)
        actions.secret(secret, InboxSecretReply.Decline())
        assertEquals(setOf("s"), actions.actions.value.outdated)
        actions.handoff(handoff, InboxHandoffAction.OPENED)
        assertEquals(setOf("s", "h"), actions.actions.value.outdated)
        // The host words these two refusals differently (ui_control.rs:140-160).
        client.secretResult = CoreActionResult.Rejected("Update the remote machine to answer its secret requests from here", reason = "failed_precondition")
        client.handoffResult = CoreActionResult.Rejected("Update the remote machine to change its threads from here", reason = "failed_precondition")
        listOf("s", "h").forEach(actions::clearError)
        actions.secret(secret, InboxSecretReply.Decline())
        actions.handoff(handoff, InboxHandoffAction.OPENED)
        assertEquals(setOf("s", "h"), actions.actions.value.outdated)
        client.secretResult = CoreActionResult.Rejected("The value is not allowed.", reason = "failed_precondition")
        actions.secret(secret, InboxSecretReply.Decline())
        assertEquals("Another refusal is not about the machine", setOf("h"), actions.actions.value.outdated)
    }

    @Test
    fun aRefusedAnswerThatWasSkippedIsNotALoadingError() {
        val client = Client(items = listOf(decision("b", "Ship the release?"), question("a")))
        client.decisionResult = CoreActionResult.Rejected("You cannot answer this.")
        decisions(client).use { screen ->
            screen.tap("Submit decision")
            screen.tap("Skip")
            screen.awaitText("You cannot answer this.")
            assertFalse(screen.texts().contains("Some decisions could not be loaded."))
            assertFalse(screen.texts().contains("Retry"))
            screen.tap("Show request")
            screen.awaitText("Ship the release?")
        }
    }

    @Test
    fun unreadableThreadsOfAnUnpairedMachineAreForgotten() {
        hello("env_9")
        HostLiveFeatureFrameBus.dispatch(
            "env_9",
            JSONObject().put("type", "inbox").put("items", JSONArray())
                .put("unreadable", JSONObject().put("threadIds", JSONArray(listOf("thr_7"))).put("total", 1)),
        )
        decisions(Client()).use { screen ->
            screen.awaitText("No pending thread requests")
            assertFalse(screen.texts().contains("Some decisions could not be loaded."))
        }
    }

    @Test
    fun aSideChatRefusedByAnOutdatedMachineIsRecognised() = runTest(UnconfinedTestDispatcher()) {
        val item = question("a")
        val client = Client(items = listOf(item)).apply { sideChatResult = OUTDATED to null }
        val actions = InboxQueueViewModel(client, backgroundScope)
        actions.custom(item, item.questions.single(), "/side")
        actions.submit(item) {}
        assertEquals(setOf("a"), actions.actions.value.outdated)
    }

    // ---- P2-09: Inbox text search ----

    @Test
    fun inboxSearchMatchesThreadPromptAndMachineAlongsideTheFilters() {
        val client = Client(
            items = listOf(
                question("a", title = "Which port?", threadTitle = "Fix the build"),
                decision("b", "Ship the release?"),
                question("c", env = "env_2", thread = "thr_3", title = "Delete the branch?", threadTitle = "Cleanup"),
            ),
        )
        val navigator = navigatorFor(client)
        shell(navigator) { InboxScreen(client, onOpenPairing = {}, onOpenThread = {}) }.use { screen ->
            fun visible() = listOf("Which port?", "Ship the release?", "Delete the branch?").filter { title -> screen.texts().any { it == title } }
            assertEquals(3, visible().size)
            screen.type("fix the")
            assertEquals(listOf("Which port?"), visible())
            screen.type("TONIGHT")
            assertEquals(listOf("Ship the release?"), visible())
            screen.type("laptop")
            assertEquals(listOf("Delete the branch?"), visible())
            screen.tap("Decisions")
            assertTrue("Search and type filter apply together", visible().isEmpty())
            screen.awaitText("No matching requests")
            screen.tap("Clear search")
            assertEquals(listOf("Ship the release?"), visible())
        }
    }

    // ---- P2-07: undo after delete ----

    private fun row(env: String = "env_1") = ThreadsViewModel(
        coreClient = Client(threads = listOf(thread("thr_1", env, "Fix the build"))), scope = CoroutineScope(UnconfinedTestDispatcher()),
    ).uiState.value.listItems.filterIsInstance<ThreadListV2Entry.ThreadRow>().single()

    private fun receipts(vararg rows: Pair<String, String>) = JSONObject().put(
        "deleteReceipts", JSONArray(rows.map { (receipt, thread) -> JSONObject().put("receiptId", receipt).put("threadId", thread) }),
    ).toString()

    @Test
    fun undoAfterDeleteRestoresTheThreadFromItsReceipt() = runTest(UnconfinedTestDispatcher()) {
        hello("env_1")
        hostStatus("env_1", softDelete = true)
        val client = Client { call ->
            CoreValueResult.Success(if (call.method == "list_delete_receipts") receipts("del_other" to "thr_2", "del_1" to "thr_1") else "{}")
        }
        val controller = ThreadsRowActionsController(client, backgroundScope) { 0L }
        controller.performAction(ThreadRowAction.Delete, row(), null)
        controller.confirmDelete()
        assertEquals(listOf("env_1::thr_1"), client.deleted)
        assertEquals("Deleted thread", controller.state.value.undoNotice?.message)
        controller.undo()
        val restore = client.rpcCalls.single { it.method == "restore_deleted_thread" }
        assertEquals("env_1", restore.environmentId)
        assertEquals("del_1", restore.params.getString("receiptId"))
        assertNull(controller.state.value.undoNotice)
        assertNull(controller.state.value.alert)
    }

    @Test
    fun undoIsNotOfferedWhenTheHostKeepsNoDeletedThreads() = runTest(UnconfinedTestDispatcher()) {
        hello("env_1")
        hostStatus("env_1", softDelete = false)
        val client = Client { CoreValueResult.Success(receipts("del_1" to "thr_1")) }
        val controller = ThreadsRowActionsController(client, backgroundScope) { 0L }
        controller.performAction(ThreadRowAction.Delete, row(), null)
        controller.confirmDelete()
        assertEquals(1, client.deleted.size)
        assertNull(controller.state.value.undoNotice)
    }

    @Test
    fun aFailedRestoreIsReported() = runTest(UnconfinedTestDispatcher()) {
        hello("env_1")
        hostStatus("env_1", softDelete = true)
        val client = Client { call ->
            if (call.method == "list_delete_receipts") CoreValueResult.Success(receipts("del_1" to "thr_1")) else CoreValueResult.Failure("The receipt expired.")
        }
        val controller = ThreadsRowActionsController(client, backgroundScope) { 0L }
        controller.performAction(ThreadRowAction.Delete, row(), null)
        controller.confirmDelete()
        controller.undo()
        assertEquals("The receipt expired.", controller.state.value.alert?.message)
    }

    // ---- P2-08: host snooze presets ----

    private fun settingsFrame(vararg presets: JSONObject) = JSONObject().put("type", "settings")
        .put("settings", JSONObject().put("snoozePresets", JSONArray(presets.toList())))

    private fun after(minutes: Int) = JSONObject().put("kind", "after").put("minutes", minutes)

    @Test
    fun theSnoozeMenuShowsThePresetsOfTheThreadsHost() {
        val now = System.currentTimeMillis()
        val client = Client(threads = listOf(thread("thr_1", "env_1", "On Studio", now), thread("thr_2", "env_2", "On Laptop", now)))
        listOf("env_1", "env_2").forEach(::hello)
        HostLiveFeatureFrameBus.dispatch("env_1", settingsFrame(after(25), JSONObject().put("kind", "at").put("day", "someday").put("time", "09:00"), after(0)))
        shell(navigatorFor(client)) { ThreadsScreen(coreClient = client, onOpenPairing = null, onOpenThread = {}) }.use { screen ->
            screen.awaitText("On Studio")
            screen.longPress("On Studio")
            screen.tap("Snooze")
            screen.awaitText("In 25 minutes")
            assertFalse("A default preset must not be added to the host's own", screen.texts().any { it == "In 3 hours" })
            HostLiveFeatureFrameBus.dispatch("env_1", settingsFrame(after(45)))
            // An open submenu keeps its rows so they do not move under a finger. The next one has the new presets.
            screen.tap("Back")
            screen.tap("Snooze")
            screen.awaitText("In 45 minutes")
        }
        shell(navigatorFor(client)) { ThreadsScreen(coreClient = client, onOpenPairing = null, onOpenThread = {}) }.use { screen ->
            screen.awaitText("On Laptop")
            screen.longPress("On Laptop")
            screen.tap("Snooze")
            screen.awaitText("In 3 hours")
            assertFalse(screen.texts().any { it == "In 45 minutes" })
        }
    }

    // ---- P2-02: project grouping ----

    private fun setGrouping(mode: SettingsProjectGrouping) = settingsPrefs().edit()
        .putString("blob_v1", JSONObject().put("choices", JSONObject().put("grouping.mode", mode.ordinal)).toString()).commit()

    @Test
    fun theProjectFilterFollowsTheStoredGroupingMode() {
        val client = Client(
            threads = listOf(
                thread("thr_1", "env_1", "Studio work", root = "/u/one/app"),
                thread("thr_2", "env_2", "Laptop work", root = "/u/two/app"),
                thread("thr_3", "env_1", "Nested work", root = "/u/one/mono/packages/app"),
            ),
            projects = listOf(
                PaletteProject("env_1", "p1", "app", "/u/one/app"),
                PaletteProject("env_2", "p2", "app", "/u/two/app"),
                PaletteProject("env_1", "p3", "app", "/u/one/mono/packages/app"),
                PaletteProject("env_1", "p4", "mono", "/u/one/mono"),
            ),
        )
        val viewModel = ThreadsViewModel(coreClient = client, scope = CoroutineScope(Dispatchers.Unconfined))
        fun labels() = viewModel.uiState.value.availableProjects.map { it.label }.sorted()
        fun titles() = viewModel.uiState.value.listItems.filterIsInstance<ThreadListV2Entry.ThreadRow>().map { it.thread.title }.sorted()
        shell(navigatorFor(client)) { ThreadsScreen(coreClient = client, onOpenPairing = null, onOpenThread = {}, viewModel = viewModel) }.use { screen ->
            // The list is computed on a background dispatcher.
            fun <T> awaitEquals(message: String, expected: T, actual: () -> T) {
                repeat(100) {
                    if (actual() == expected) return
                    // discipline-allow: test-fixed-sleep bounded polling that ends as soon as the value is right
                    Thread.sleep(50)
                    screen.settle()
                }
                assertEquals(message, expected, actual())
            }
            awaitEquals("One project per repository", listOf("app", "mono")) { labels() }
            viewModel.selectProject(viewModel.uiState.value.availableProjects.first { it.label == "app" }.key)
            awaitEquals("Every copy of the repository", listOf("Laptop work", "Nested work", "Studio work")) { titles() }

            setGrouping(SettingsProjectGrouping.REPOSITORY_PATH)
            awaitEquals("Monorepo paths are their own projects", 3) { labels().size }
            awaitEquals("The nested path is another project", listOf("Laptop work", "Studio work")) { titles() }

            setGrouping(SettingsProjectGrouping.SEPARATE)
            awaitEquals("Every workspace is its own project", 4) { labels().size }
            val options = viewModel.uiState.value.availableProjects
            awaitEquals("A project key of another mode shows all projects", 3) { titles().size }
            awaitEquals("Paging starts again for all projects", true) {
                client.indexRequests.lastOrNull()?.let { it.searchQuery.isNullOrEmpty() && it.projectKey == null } == true
            }
            viewModel.updateSearchQuery("work")
            awaitEquals("The host searches all projects too", listOf<String?>(null)) {
                client.indexRequests.filter { it.searchQuery == "work" }.map { it.projectKey }
            }
            viewModel.updateSearchQuery("")
            assertEquals("Projects with the same name can be told apart", 4, options.map { it.label to it.machines }.distinct().size)
            viewModel.selectProject(options.single { it.machines.orEmpty().contains("Laptop") }.key)
            awaitEquals("Only the picked workspace", listOf("Laptop work")) { titles() }
        }
    }

    // ---- P2-92: ZIP entry to chat ----

    @Test
    fun aZipEntryIsAddedToTheThreadsDraft() {
        val zip = ByteArrayOutputStream().also { out ->
            ZipOutputStream(out).use { it.putNextEntry(ZipEntry("notes.txt")); it.write("hello zip".toByteArray()); it.closeEntry() }
        }.toByteArray()
        val client = Client(attachment = HostMediaPayload("bundle.zip", "application/zip", zip))
        val registry = GoatDestinationRegistry().apply { registerRichContentDestinations(client) }
        val navigator = GoatNavigator(GoatNavigationState(), registry)
        navigator.navigate(GoatRoute.ThreadAttachment(GoatThreadRef("env_1", "thr_1"), "att_1", "bundle.zip", "application/zip"))
        lateinit var activity: ComponentActivity
        Screen {
            activity = LocalContext.current as ComponentActivity
            CompositionLocalProvider(LocalGoatNavigator provides navigator) { registry.Content(requireNotNull(navigator.topRoute)) }
        }.use { screen ->
            screen.awaitText("notes.txt")
            screen.tap("notes.txt")
            screen.awaitText("hello zip")
            if (screen.texts().none { it == "Add to chat" }) screen.tap("actions")
            screen.tap("Add to chat")
            val drafts = ViewModelProvider(activity)[WorkspaceTabViewModelsHolder::class.java].draftStore(client)
            repeat(100) {
                if (drafts.get("env_1::thr_1").attachments.isNotEmpty()) return@repeat
                // discipline-allow: test-fixed-sleep bounded polling that ends as soon as the file is in the draft
                Thread.sleep(20)
                screen.settle()
            }
            val added = drafts.get("env_1::thr_1").attachments.single()
            assertEquals("notes.txt", added.name)
            assertEquals(9L, added.sizeBytes)
            val stored = context.contentResolver.openInputStream(android.net.Uri.parse(added.uriString))!!.use { it.readBytes() }
            assertArrayEquals("hello zip".toByteArray(), stored)
            val path = requireNotNull(android.net.Uri.parse(added.uriString).path)
            assertTrue("A file from a host stays out of device backups", path.startsWith(context.noBackupFilesDir.path))
        }
    }

    // ---- P2-74: history search failure ----

    private class SearchClient(private val base: PreviewGoatCoreClient = PreviewGoatCoreClient()) : GoatCoreClient by base {
        var result: CoreValueResult<List<ThreadMessageSearchMatch>> = CoreValueResult.Failure("Search index is rebuilding.")
        override suspend fun searchThreadMessages(environmentIds: List<String>, query: String) = result
    }

    @Test
    fun aFailedHistorySearchIsAnErrorThatCanBeRetried() = runTest(UnconfinedTestDispatcher()) {
        val client = SearchClient()
        val services = LiveWave11FThreadServices(client)
        try {
            val search = requireNotNull(services.historySearch)
            val failure = runCatching { search.search(HistorySearchRequest("port", HistorySearchScope.ALL, "env_1::thr_1")) }.exceptionOrNull()
            assertNotNull("A failed search must not look like an empty result", failure)
            assertEquals("Search index is rebuilding.", failure!!.message)
            val controller = HistorySearchController(search, "env_1::thr_1", "port", backgroundScope, debounceMs = 0L)
            controller.retry()
            assertEquals(HistorySearchStatus.FAILED, controller.state.value.status)
            assertFalse(controller.state.value.showEmptyState)
            client.result = CoreValueResult.Success(emptyList())
            controller.retry()
            assertEquals(HistorySearchStatus.DONE, controller.state.value.status)
            assertTrue(controller.state.value.showEmptyState)
        } finally {
            services.close()
        }
    }

    @Test
    fun noMatchesWhileOneMachineCouldNotBeSearchedIsAnError() = runTest(UnconfinedTestDispatcher()) {
        val empty = CoreValueResult.Success("""{"searchThreads":{"hits":[]}}""")
        val hit = CoreValueResult.Success("""{"searchThreads":{"hits":[{"threadId":"thr_1","title":"Fix","source":"user","snippet":"port"}]}}""")
        var studio: CoreValueResult<String> = empty
        var laptop: CoreValueResult<String> = CoreValueResult.Failure("Laptop is offline.", isUnavailable = true)
        val client = Client(reply = { if (it.environmentId == "env_1") studio else laptop })
        val services = LiveWave11FThreadServices(client)
        try {
            val search = requireNotNull(services.historySearch)
            val request = HistorySearchRequest("port", HistorySearchScope.ALL, "env_1::thr_1")
            assertEquals("Laptop is offline.", runCatching { search.search(request) }.exceptionOrNull()?.message)
            studio = CoreValueResult.Failure("Studio is busy.")
            assertEquals("Studio is busy.", runCatching { search.search(request) }.exceptionOrNull()?.message)
            studio = hit
            assertEquals("Matches that were found are still shown", 1, search.search(request).hits.size)
            studio = empty
            laptop = empty
            assertEquals(0, search.search(request).hits.size)
        } finally {
            services.close()
        }
    }
}
