package si.goat.mobile

import android.content.Context
import android.content.ContextWrapper
import android.content.SharedPreferences
import androidx.compose.runtime.CompositionLocalProvider
import androidx.test.core.app.ApplicationProvider
import java.util.Locale
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.ThreadMessageSearchMatch
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.HostLiveFeatureFrameBus
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.inbox.InboxQuestion
import si.goat.mobile.features.inbox.InboxQuestionAnswer
import si.goat.mobile.features.inbox.InboxQueueClient
import si.goat.mobile.features.inbox.InboxQueueItem
import si.goat.mobile.features.inbox.InboxQueueKind
import si.goat.mobile.features.inbox.InboxQueueSnapshot
import si.goat.mobile.features.inbox.InboxRequestRef
import si.goat.mobile.features.inbox.InboxResponseCapability
import si.goat.mobile.features.inbox.registerInboxDestinations
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.settings.SettingsLocalPrefsStore
import si.goat.mobile.features.settings.pages.SettingsControlIds
import si.goat.mobile.features.threads.PendingThreadDraft
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.features.threads.ThreadsIndexPageRequest
import si.goat.mobile.features.threads.ThreadsIndexPageResult
import si.goat.mobile.features.threads.ThreadsListActionsClient
import si.goat.mobile.features.threads.ThreadsListClient
import si.goat.mobile.features.threads.detail.ThreadPendingJumps
import si.goat.mobile.features.threads.list.BotThreadsSwitch
import si.goat.mobile.features.threads.list.ComposeTestScreen
import si.goat.mobile.features.threads.list.ManualUnreadThreads
import si.goat.mobile.features.threads.list.ThreadHostAccessSnapshot
import si.goat.mobile.features.threads.list.ThreadHostAccessStore
import si.goat.mobile.features.threads.list.ThreadHostRoute
import si.goat.mobile.features.threads.list.ThreadListSettingsStore
import si.goat.mobile.features.threads.list.ThreadListV2Entry
import si.goat.mobile.features.threads.list.ThreadListV2ShelfKind
import si.goat.mobile.features.threads.list.ThreadsScreen
import si.goat.mobile.features.threads.list.ThreadsViewModel
import si.goat.mobile.features.threads.list.arrangeThreadsRows
import si.goat.mobile.features.threads.list.formatThreadDeletionMessage
import si.goat.mobile.features.threads.list.threadsHiddenUnderBots
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.preview.PreviewGoatCoreClient

/** Beta .24 lane A2: the switches, remote actions, message matches and Inbox questions of the thread list (TH-02 to TH-05, TH-17 to TH-19). */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], qualifiers = "en-w411dp-h891dp-xhdpi", application = android.app.Application::class)
class Beta24ThreadListInboxTest {
    private lateinit var originalLocale: Locale
    private val context: Context get() = ApplicationProvider.getApplicationContext()

    @Before
    fun setUp() {
        originalLocale = Locale.getDefault()
        Locale.setDefault(Locale.US)
        reset()
    }

    @After
    fun tearDown() {
        Locale.setDefault(originalLocale)
        reset()
    }

    private fun reset() {
        ThreadHostAccessStore.clearForTesting()
        ManualUnreadThreads.resetForTesting()
        HostLiveFeatureFrameBus.clearForTesting()
        ThreadPendingJumps.requests.value.forEach { (thread, message) -> ThreadPendingJumps.finish(thread, message) }
        for (name in listOf(SettingsLocalPrefsStore.PREFS_NAME, "goat_threads_filters")) {
            context.getSharedPreferences(name, Context.MODE_PRIVATE).edit().clear().commit()
        }
    }

    // ---- fixtures ----

    /** A live-shaped client. It records what the list and the Inbox send. */
    private class Client(
        private val base: PreviewGoatCoreClient = PreviewGoatCoreClient(),
        threads: List<ThreadSummary> = emptyList(),
        metadata: List<ThreadListItemMetadata> = emptyList(),
        items: List<InboxQueueItem> = emptyList(),
        private val matches: List<ThreadMessageSearchMatch> = emptyList(),
    ) : GoatCoreClient by base, InboxQueueClient, ThreadsListClient by base, ThreadsListActionsClient by base, LiveViewHostRpc {
        override val workspace: StateFlow<WorkspaceSnapshot> = MutableStateFlow(
            base.workspace.value.copy(
                isOffline = false, isLoading = false, threads = threads, bots = emptyList(), inboxItems = emptyList(),
                hosts = listOf(HostConnectionSummary("env_1", "Studio", ConnectionRouteKind.PEN_RELAY, "", isActive = true, isOnline = true)),
            ),
        )
        override val inboxQueue = MutableStateFlow(InboxQueueSnapshot(items = items))
        override val threadsListMetadata: StateFlow<Map<String, ThreadListItemMetadata>> = MutableStateFlow(metadata.associateBy { it.threadId })
        override val pendingThreadDrafts: StateFlow<List<PendingThreadDraft>> = MutableStateFlow(emptyList())
        val sent = mutableListOf<Pair<String, String>>()

        private fun record(action: String, id: String): CoreActionResult = CoreActionResult.Accepted.also { sent += action to id }
        override suspend fun archiveThread(threadId: String) = record("archive", threadId)
        override suspend fun deleteThread(threadId: String) = record("delete", threadId)
        override suspend fun stopThread(threadId: String) = record("stop", threadId)
        override suspend fun regenerateThreadTitle(threadId: String) = record("title", threadId)
        override suspend fun respondInboxApproval(ref: InboxRequestRef, decision: String) = record(decision, ref.requestId)
        override suspend fun answerInboxQuestions(ref: InboxRequestRef, answers: Map<String, InboxQuestionAnswer>) = record("answer", ref.requestId)
        override suspend fun loadThreadsIndexPage(request: ThreadsIndexPageRequest) = CoreValueResult.Success(
            ThreadsIndexPageResult(threads = workspace.value.threads, messageMatches = if (request.searchQuery.isBlank()) emptyList() else matches),
        )
        override suspend fun performLiveViewRpc(environmentId: String?, method: String, params: JSONObject, clientRequestId: String?) =
            CoreValueResult.Success("{}")
        override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) = Unit
    }

    private fun thread(
        id: String,
        title: String,
        environmentId: String = "env_1",
        status: ThreadListStatus = ThreadListStatus.READY,
    ) = ThreadSummary(
        id = "$environmentId::$id", title = title, projectName = "goat", environmentName = environmentId, updatedRelativeLabel = "1m",
        environmentId = environmentId, threadStatus = status, isRunning = status == ThreadListStatus.WORKING, updatedEpochMs = NOW,
    )

    private fun meta(thread: ThreadSummary) = ThreadListItemMetadata(
        threadId = thread.id, environmentId = thread.environmentId, status = thread.threadStatus ?: ThreadListStatus.READY,
        hasActiveRun = thread.isRunning, lastPromptEpochMs = NOW, hasParsedPromptTimestamp = true,
    )

    private fun model(client: GoatCoreClient) = ThreadsViewModel(coreClient = client, scope = CoroutineScope(UnconfinedTestDispatcher()))

    private fun navigatorFor(client: Client) = GoatNavigator(
        GoatNavigationState(),
        GoatDestinationRegistry().apply {
            registerInboxDestinations(client)
            register(GoatRouteName.Thread) {}
        },
    )

    private fun screen(client: GoatCoreClient, model: ThreadsViewModel = model(client), navigator: GoatNavigator = navigatorFor(client as Client)) =
        ComposeTestScreen {
            CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                ThreadsScreen(coreClient = client, onOpenPairing = null, onOpenThread = {}, viewModel = model)
            }
        }

    /** What the settings page does when its switch is tapped. */
    private fun flip(id: String, on: Boolean) = SettingsLocalPrefsStore { context }.putToggle(id, on)

    private fun ComposeTestScreen.shows(label: String) = texts().any { it == label }

    private fun ComposeTestScreen.await(message: String, condition: () -> Boolean) {
        repeat(100) {
            if (condition()) return
            // discipline-allow: test-fixed-sleep bounded polling that ends as soon as the list has changed
            Thread.sleep(20)
            settle()
        }
        assertTrue("$message: ${texts()}", condition())
    }

    private fun ThreadsViewModel.rows() = uiState.value.listItems.filterIsInstance<ThreadListV2Entry.ThreadRow>().map { it.thread.title }

    // ---- TH-02: the Working section switch ----

    @Test
    fun theWorkingSectionSwitchDecidesWhetherActiveThreadsCanBeMoved() {
        val threads = listOf(thread("thr_1", "First"), thread("thr_2", "Second"))
        val client = Client(threads = threads, metadata = threads.map(::meta))
        val model = model(client)
        screen(client, model).use { screen ->
            fun canMove(): Boolean {
                screen.longPress("Second")
                return screen.shows("Move up").also {
                    model.setOpenMenuRow(null)
                    screen.settle()
                }
            }
            assertFalse("On: active threads cannot be moved", canMove())
            flip(SettingsControlIds.THREAD_WORKING_SECTION, false)
            screen.await("Off: they can") { canMove() }
            flip(SettingsControlIds.THREAD_WORKING_SECTION, true)
            screen.await("On again: they cannot") { !canMove() }
        }
    }

    @Test
    fun theWorkingSectionSwitchAddsAndRemovesTheWorkingShelf() {
        val waiting = thread("thr_1", "Runs elsewhere")
        val client = Client(threads = listOf(waiting), metadata = listOf(meta(waiting).copy(isWorkingShelfCandidate = true)))
        fun ThreadsViewModel.hasShelf() = uiState.value.listItems.any { it is ThreadListV2Entry.ShelfHeader }
        val model = model(client)
        screen(client, model).use { screen ->
            screen.await("On: the shelf holds the thread") { model.hasShelf() && screen.shows("Working (1)") && model.rows().isEmpty() }
            flip(SettingsControlIds.THREAD_WORKING_SECTION, false)
            screen.await("Off: the thread is an active row") { !model.hasShelf() && model.rows() == listOf("Runs elsewhere") }
        }
        val later = model(client)
        screen(client, later).use { screen -> screen.await("A new list starts with the saved choice") { !later.hasShelf() && later.rows().size == 1 } }
    }

    @Test
    fun theWorkingSectionSwitchMovesWorkALiveHostDelegated() = runTest {
        val (client, bridge) = live(testScheduler)
        val launchedBy = JSONObject().put("kind", "launch").put("via", "delegate_task").put("threadId", "thr_far").put("environmentId", "env_9")
        val card = JSONObject().put("id", "thr_4").put("title", "Delegated here").put("status", "running").put("activeRunId", "run_1")
            .put("createdAt", "2026-12-20T00:00:00Z").put("launchedBy", launchedBy)
        bridge.emitInboundFrame("env_1", "socket", JSONObject().put("type", "cards_changed").put("cards", JSONArray(listOf(card))).toString())
        ThreadListSettingsStore.attach(context)
        val model = ThreadsViewModel(coreClient = client, scope = CoroutineScope(UnconfinedTestDispatcher(testScheduler)))
        model.screenShown()
        fun shelves() = model.uiState.value.listItems.filterIsInstance<ThreadListV2Entry.ShelfHeader>().map { it.kind to it.count }
        assertEquals(listOf(ThreadListV2ShelfKind.WORKING to 1), shelves())
        assertFalse("Delegated here" in model.rows())
        flip(SettingsControlIds.THREAD_WORKING_SECTION, false)
        assertEquals(emptyList<Any>(), shelves())
        assertTrue("Delegated here" in model.rows())
    }

    // ---- TH-03: Show GOAT Bot threads ----

    @Test
    fun theBotThreadsSwitchShowsAndHidesBotThreads() {
        val own = thread("thr_1", "My work")
        val session = thread("goat-bot-session:1", "Bot conversation")
        val work = thread("thr_3", "Bot research")
        val coding = thread("thr_4", "Bot coding", status = ThreadListStatus.WORKING)
        val client = Client(
            threads = listOf(own, session, work, coding),
            metadata = listOf(
                meta(own),
                meta(session).copy(isBotSession = true),
                meta(work).copy(botWorkKind = "general"),
                meta(coding).copy(botWorkKind = "coding", isCodingBotWork = true),
            ),
        )
        val model = model(client)
        fun folded() = model.uiState.value.listItems.filterIsInstance<ThreadListV2Entry.BotsFoldHeader>().sumOf { it.count }
        screen(client, model).use { screen ->
            screen.await("Off at first") { model.rows() == listOf("My work") }
            assertEquals(1, folded())

            flip(SettingsControlIds.THREAD_SHOW_GOAT_BOT, true)
            screen.await("The switch under Threads shows them") { model.rows().toSet() == setOf("My work", "Bot conversation", "Bot research") }
            assertEquals("Running bot code stays in its own fold only", 1, folded())
            screen.awaitText("Bot conversation")

            flip(SettingsControlIds.GOAT_BOT_SHOW_THREADS, false)
            screen.await("The switch under GOAT Bot hides them") { model.rows() == listOf("My work") }
            flip(SettingsControlIds.GOAT_BOT_SHOW_THREADS, true)
            screen.await("And shows them again") { model.rows().size == 3 }
            flip(SettingsControlIds.THREAD_SHOW_GOAT_BOT, false)
            screen.await("The last switch decides") { model.rows() == listOf("My work") }
        }
    }

    @Test
    fun theLastBotThreadsSwitchStillDecidesAfterARestart() {
        val threadsPageOn = BotThreadsSwitch.resolve(threadsPage = true, botPage = null, before = null)
        assertTrue(threadsPageOn.shown)
        val botPageOff = BotThreadsSwitch.resolve(threadsPage = true, botPage = false, before = threadsPageOn)
        assertFalse(botPageOff.shown)
        assertEquals("Nothing changed since", botPageOff, BotThreadsSwitch.resolve(threadsPage = true, botPage = false, before = botPageOff))
        assertTrue("Settings saves both", BotThreadsSwitch.resolve(threadsPage = true, botPage = true, before = botPageOff).shown)
        assertFalse(BotThreadsSwitch.resolve(threadsPage = null, botPage = null, before = null).shown)

        ThreadListSettingsStore.attach(context)
        flip(SettingsControlIds.THREAD_SHOW_GOAT_BOT, true)
        flip(SettingsControlIds.GOAT_BOT_SHOW_THREADS, false)
        val saved = JSONObject(context.getSharedPreferences("goat_threads_filters", Context.MODE_PRIVATE).getString("goat.threads.botThreadsSwitch.v1", null)!!)
        assertEquals(listOf(true, false, false), listOf("threadsPage", "botPage", "shown").map(saved::getBoolean))

        // A new process has another preferences object, so the store reads everything again.
        val nextStart = object : ContextWrapper(context) {
            private val settings = object : SharedPreferences by context.getSharedPreferences(SettingsLocalPrefsStore.PREFS_NAME, MODE_PRIVATE) {}
            override fun getApplicationContext() = this
            override fun getSharedPreferences(name: String, mode: Int) =
                if (name == SettingsLocalPrefsStore.PREFS_NAME) settings else super.getSharedPreferences(name, mode)
        }
        ThreadListSettingsStore.attach(nextStart)
        assertFalse(ThreadListSettingsStore.settings.value.showGoatBotThreads)
    }

    @Test
    fun aChildOfFoldedBotWorkIsNotListedAndBotThreadsJoinThePickersOnlyWhileShown() {
        val own = thread("thr_1", "My work")
        val session = thread("goat-bot-session:1", "Bot conversation").copy(isPinned = true)
        val coding = thread("thr_4", "Bot coding", status = ThreadListStatus.WORKING)
        val delegated = thread("thr_5", "Checks the bot's code")
        val threads = listOf(own, session, coding, delegated)
        val metadata = listOf(
            meta(own),
            meta(session).copy(isBotSession = true),
            meta(coding).copy(botWorkKind = "coding", isCodingBotWork = true),
            meta(delegated).copy(launchedByThreadId = coding.id, launchedByEnvironmentId = "env_1", launchedByKind = "launch", launchedByVia = "delegate_task"),
        ).associateBy { it.threadId }
        fun hidden(shown: Boolean) = threadsHiddenUnderBots(threads, metadata, emptyList(), shown)
        assertEquals(setOf(session.id, coding.id, delegated.id), hidden(false))
        assertEquals("Shown: only the fold's own threads get no row", setOf(coding.id, delegated.id), hidden(true))
        fun pinned(shown: Boolean) = arrangeThreadsRows(threads, metadata, ThreadHostAccessSnapshot(), emptyList(), NOW, shown).pinned.map { it.title }
        assertEquals(listOf(emptyList(), listOf("Bot conversation")), listOf(pinned(false), pinned(true)))
    }

    // ---- TH-04: archive and delete on another machine ----

    private fun hostStatus(vararg flags: String) {
        ThreadHostAccessStore.acceptFrame("env_1", JSONObject().put("type", "phone_hello").put("scopes", JSONArray(listOf("orchestration:operate"))))
        ThreadHostAccessStore.acceptFrame("env_1", JSONObject().put("type", "host_status").apply { flags.forEach { put(it, true) } })
        ThreadHostAccessStore.recordRoute("env_2", ThreadHostRoute("env_1", "env_2", "Laptop"))
    }

    private fun remoteClient(): Client {
        val remote = thread("thr_9", "Remote work", environmentId = "env_2")
        return Client(
            threads = listOf(remote),
            metadata = listOf(meta(remote).copy(isRemoteMachine = true, remoteMachineName = "Laptop", titleRegenerationSupported = true)),
        )
    }

    @Test
    fun aThreadOnAnotherMachineIsArchivedAndDeletedFromItsMenu() {
        hostStatus("remoteThreadCommands", "remoteDeleteArchive")
        val client = remoteClient()
        screen(client).use { screen ->
            screen.longPress("Remote work")
            screen.tap("Archive")
            assertEquals(listOf("archive" to "env_2::thr_9"), client.sent)
            screen.longPress("Remote work")
            screen.tap("Regenerate title")
            assertEquals("title" to "env_2::thr_9", client.sent.last())
            screen.longPress("Remote work")
            screen.tap("Delete")
            screen.awaitText("is deleted on Laptop. Only Laptop can restore it")
            assertEquals("Nothing is deleted before the person confirms", 2, client.sent.size)
            screen.tap("Delete")
            assertEquals("delete" to "env_2::thr_9", client.sent.last())
        }
    }

    @Test
    fun aHostThatForwardsOnlyDeleteAndArchiveOffersThose() {
        hostStatus("remoteDeleteArchive")
        screen(remoteClient()).use { screen ->
            screen.longPress("Remote work")
            assertEquals(listOf("Archive", "Delete"), listOf("Archive", "Delete", "Rename", "Regenerate title").filter { screen.shows(it) })
        }
    }

    @Test
    fun aHostThatCannotForwardThemOffersNoArchiveOrDelete() {
        hostStatus("remoteThreadCommands")
        screen(remoteClient()).use { screen ->
            screen.longPress("Remote work")
            assertTrue(screen.shows("Rename"))
            assertFalse(screen.shows("Archive") || screen.shows("Delete"))
        }
    }

    private fun live(scheduler: kotlinx.coroutines.test.TestCoroutineScheduler, reply: (String) -> String = { "{}" }): Pair<LiveGoatCoreClient, FakeNativeClientBridge> {
        val bridge = FakeNativeClientBridge().apply { rpcResponder = { rpc -> true to reply(rpc.method) } }
        val client = LiveGoatCoreClient(penChannel = PenChannel.DEV, bridge = bridge, ioDispatcher = UnconfinedTestDispatcher(scheduler))
        bridge.emitChange(
            NativeClientChange(
                revision = 1L, kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = "env_1",
                socketId = "socket", attachmentEpoch = 1L, connected = true,
            ),
        )
        fun send(frame: JSONObject) = bridge.emitInboundFrame("env_1", "socket", frame.toString())
        send(JSONObject().put("type", "phone_hello").put("environmentId", "env_1").put("label", "Studio"))
        fun card(id: String, title: String) = JSONObject().put("id", id).put("title", title).put("status", "idle")
        val remote = card("thr_9", "Remote work").put("machine", JSONObject().put("nodeId", "env_2").put("name", "Laptop"))
        send(JSONObject().put("type", "cards_changed").put("cards", JSONArray(listOf(card("thr_1", "Parser"), card("thr_2", "Release"), remote))))
        send(JSONObject().put("type", "cards_caught_up"))
        return client to bridge
    }

    @Test
    fun theLiveClientNamesTheMachineOfAnArchivedOrDeletedThread() = runTest {
        val (client, bridge) = live(testScheduler)
        assertEquals(CoreActionResult.Accepted, client.archiveThread("env_2::thr_9"))
        assertEquals(CoreActionResult.Accepted, client.deleteThread("env_2::thr_9"))
        for (method in listOf("archive_thread", "delete_thread")) {
            val rpc = bridge.sentRpcs.last { it.method == method }
            assertEquals("env_1", rpc.environmentId)
            assertEquals("thr_9", JSONObject(rpc.paramsJson).getString("threadId"))
            assertEquals("env_2", JSONObject(rpc.paramsJson).getJSONObject("machine").getString("nodeId"))
        }
    }

    // ---- TH-05: a message match opens at its message ----

    private fun match(thread: String, message: String) = ThreadMessageSearchMatch("env_1", thread, message, "assistant", "the flaky socket test")

    @Test
    fun aMessageMatchOpensItsThreadAtTheMessage() {
        val client = Client(
            threads = listOf(thread("thr_1", "Parser"), thread("thr_2", "Release"), thread("thr_3", "Fix the socket")),
            // The host names a thread by its own id, without the machine.
            matches = listOf(match("thr_2", "msg_7"), match("thr_3", "msg_8")),
        )
        val model = model(client)
        val navigator = navigatorFor(client)
        fun opened(id: String) = GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef("env_1", "env_1::$id")))
        screen(client, model, navigator).use { screen ->
            model.openSearch()
            model.updateSearchQuery("socket")
            screen.await("A match in a message lists its thread") { model.rows() == listOf("Fix the socket", "Release") }
            screen.awaitText("the flaky socket test")
            screen.tap("Fix the socket")
            assertEquals(opened("thr_3"), navigator.topRoute)
            assertEquals("A title match opens where the person left off", emptyMap<String, String>(), ThreadPendingJumps.requests.value)
            screen.tap("Release")
            assertEquals(opened("thr_2"), navigator.topRoute)
            assertEquals(mapOf("thr_2" to "msg_7"), ThreadPendingJumps.requests.value)
        }
    }

    @Test
    fun aThreadWhosePreviewHasTheWordsTooOpensAtTheMessage() {
        val client = Client(
            threads = listOf(thread("thr_2", "Release").copy(lastMessagePreview = "Now the socket test")),
            matches = listOf(match("thr_2", "msg_7")),
        )
        val model = model(client)
        screen(client, model).use { screen ->
            model.openSearch()
            model.updateSearchQuery("Socket")
            screen.awaitText("the flaky socket test")
            assertEquals("Listed once", listOf("Release"), model.rows())
            screen.tap("Release")
            assertEquals(mapOf("thr_2" to "msg_7"), ThreadPendingJumps.requests.value)
        }
    }

    @Test
    fun aMatchWithoutAMessageIdOpensTheThreadNormally() {
        val client = Client(threads = listOf(thread("thr_2", "Release")), matches = listOf(match("thr_2", "hit-0")))
        val model = model(client)
        screen(client, model).use { screen ->
            model.openSearch()
            model.updateSearchQuery("socket")
            screen.await("Listed") { model.rows() == listOf("Release") }
            screen.tap("Release")
            assertEquals(emptyMap<String, String>(), ThreadPendingJumps.requests.value)
        }
    }

    @Test
    fun aLiveSearchListsThreadsFoundOnlyInAMessage() = runTest {
        val hit = JSONObject().put("threadId", "thr_2").put("messageId", "msg_7").put("source", "assistant").put("snippet", "the flaky socket test")
        val (client, _) = live(testScheduler) { method ->
            if (method == "search_threads") JSONObject().put("searchThreads", JSONObject().put("matches", JSONArray(listOf(hit)))).toString() else "{}"
        }
        val model = ThreadsViewModel(coreClient = client, scope = CoroutineScope(UnconfinedTestDispatcher(testScheduler)))
        model.screenShown()
        assertTrue("${model.rows()}", "Release" in model.rows())
        model.updateSearchQuery("socket")
        assertEquals(listOf("Release"), model.rows())
    }

    // ---- TH-17: the delete message ----

    @Test
    fun theDeleteMessageNamesTheListOnThisPhone() {
        val message = formatThreadDeletionMessage("Fix sync", isRemoteMachine = false, remoteMachineName = null, softDeleteReceipts = true)
        assertFalse(message, "computer" in message)
        assertTrue(message, "Settings › Archived threads on this phone" in message)
    }

    // ---- TH-18: dismissing a question in the Inbox ----

    private fun question(id: String, capability: InboxResponseCapability = InboxResponseCapability.LIVE) = InboxQueueItem(
        id = id, kind = InboxQueueKind.QUESTION, machineId = "env_1", machineLabel = "Studio", threadTitle = "Release", title = "Which port?",
        environmentId = "env_1", requestId = "req-$id", threadId = "thr_1", questions = listOf(InboxQuestion("q1", "Which port?")),
        canOperate = true, responseCapability = capability,
    )

    private fun decisions(client: Client): ComposeTestScreen {
        val navigator = navigatorFor(client).also { it.navigate(GoatRoute.Decisions) }
        return ComposeTestScreen {
            CompositionLocalProvider(LocalGoatNavigator provides navigator) { navigator.topRoute?.let { navigator.registry.Content(it) } }
        }
    }

    @Test
    fun aQuestionIsDismissedInTheInboxWithoutAnAnswer() {
        val client = Client(items = listOf(question("a")))
        decisions(client).use { screen ->
            screen.awaitText("Which port?")
            screen.tap("Dismiss without answering")
            assertEquals(listOf("cancel" to "req-a"), client.sent)
        }
    }

    @Test
    fun aQuestionThatCannotBeAnsweredHereCannotBeDismissedEither() {
        val client = Client(items = listOf(question("a", InboxResponseCapability.OTHER)))
        decisions(client).use { screen ->
            screen.awaitText("Which port?")
            assertFalse(screen.shows("Dismiss without answering"))
        }
    }

    // ---- TH-19: stopping a child thread of this machine ----

    @Test
    fun aRunningChildThreadIsStoppedFromTheList() {
        val parent = thread("thr_1", "Plan the release")
        val running = thread("thr_2", "Write the notes", status = ThreadListStatus.WORKING)
        val done = thread("thr_3", "Check the links", status = ThreadListStatus.WAITING)
        val held = thread("thr_4", "Ask the provider", status = ThreadListStatus.WAITING).copy(isRunning = true)
        fun child(of: ThreadSummary) = meta(of).copy(launchedByThreadId = parent.id, launchedByEnvironmentId = "env_1", launchedByKind = "launch")
        val client = Client(threads = listOf(parent, running, done, held), metadata = listOf(meta(parent), child(running), child(done), child(held)))
        val model = model(client)
        screen(client, model).use { screen ->
            val group = model.uiState.value.listItems.filterIsInstance<ThreadListV2Entry.LaunchGroupRow>().single()
            model.toggleLaunchGroup(group.parentKey, group.expanded)
            screen.await("The children are listed") { model.rows().size == 4 }
            for (title in listOf("Plan the release", "Check the links")) {
                screen.longPress(title)
                assertFalse("$title has nothing to stop", screen.shows("Stop"))
                model.setOpenMenuRow(null)
                screen.settle()
            }
            screen.longPress("Write the notes")
            screen.tap("Stop")
            screen.longPress("Ask the provider")
            screen.tap("Stop")
            assertEquals(listOf("stop" to "env_1::thr_2", "stop" to "env_1::thr_4"), client.sent)
        }
    }

    private companion object {
        const val NOW = 1_800_000_000_000L
    }
}
