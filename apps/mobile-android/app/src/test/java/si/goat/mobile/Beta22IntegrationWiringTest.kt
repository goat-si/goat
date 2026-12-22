package si.goat.mobile

import kotlinx.coroutines.flow.MutableStateFlow
import si.goat.mobile.app.CutoverMigrationState
import si.goat.mobile.core.rpc.CutoverGatedGoatCoreClient
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.ffi.NativeOutboxKind
import si.goat.mobile.core.ffi.NativeOutboxEntryRecord
import si.goat.mobile.features.threads.detail.isDeliveryUnconfirmed
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import android.net.Uri
import android.os.Looper
import androidx.activity.compose.setContent
import androidx.lifecycle.ViewModelProvider
import java.io.ByteArrayInputStream
import java.io.File
import java.time.Duration
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.withContext
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.app.GoatNativeApplication
import si.goat.mobile.app.MainActivity
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.LiveGoatCoreClientCardRestart
import si.goat.mobile.designsystem.theme.GoatTextAppearance
import si.goat.mobile.features.bots.LiveGoatBotOutbox
import si.goat.mobile.features.bots.chat.GoatBotDelivery
import si.goat.mobile.features.bots.chat.GoatBotEntry
import si.goat.mobile.features.devtools.diff.resolveThreadReviewArgs
import si.goat.mobile.features.settings.pages.SettingsAppearanceModel
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.OutboxMessageItem
import si.goat.mobile.features.threads.OutboxStatus
import si.goat.mobile.features.threads.ServerQueueAndHoldStore
import si.goat.mobile.features.threads.detail.DurableAttachmentCopies
import si.goat.mobile.features.threads.detail.ThreadDraftEntry
import si.goat.mobile.features.threads.detail.ThreadDraftHandOver
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.features.threads.detail.ThreadViewModel
import si.goat.mobile.features.threads.detail.parseStoredUsagePage
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatTerminalTarget
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.WorkspaceTabViewModelsHolder
import si.goat.mobile.navigation.rememberLazyWorkspaceComposerHooks
import si.goat.mobile.preview.PreviewGoatCoreClient

/** What the Beta .22 lanes only do together: drafts across a restart, and one lane's data on another lane's screen. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi", instrumentedPackages = ["si.goat.mobile.beta22integration"])
class Beta22IntegrationWiringTest : Beta22ThreadSteerSyncHarness() {
    private val app get() = RuntimeEnvironment.getApplication()

    /** The store the next process reads: a new one over what this one saved. */
    private fun afterAppKill(): ThreadDraftStore {
        ThreadDraftStore.installDefaultPersistence(app)
        return ThreadDraftStore.forProcess()
    }

    private fun picked(address: String) = ComposerAttachment(
        id = "att-1", name = "photo.png", kind = AttachmentKind.IMAGE, sizeLabel = "3 B", uriString = address, mimeType = "image/png", sizeBytes = 3L,
    )

    @Test
    fun anUnsentDraftIsStillThereAfterTheAppIsKilled() {
        assertTrue(app is GoatNativeApplication)
        assertNotNull("The application installs it before any screen", ThreadDraftStore.defaultPersistence)
        val controller = Robolectric.buildActivity(MainActivity::class.java).setup()
        try {
            val client = (app as GoatNativeApplication).coreClient
            val drafts = ViewModelProvider(controller.get())[WorkspaceTabViewModelsHolder::class.java].draftStore(client)
            drafts.mutate(key) { it.copy(draftText = "Finish the release notes", draftRevision = it.draftRevision + 1L) }
        } finally {
            controller.pause().stop().destroy()
        }
        assertEquals("Finish the release notes", afterAppKill().get(key).draftText)
    }

    @Test
    fun twoWindowsShareOneStoreAndTheDemoKeepsItsDraftsToItself() {
        val client = (app as GoatNativeApplication).coreClient
        val first = WorkspaceTabViewModelsHolder().draftStore(client)
        assertSame("A second window must not save over the first one's drafts", first, WorkspaceTabViewModelsHolder().draftStore(client))
        WorkspaceTabViewModelsHolder().draftStore(PreviewGoatCoreClient()).put(key, ThreadDraftEntry(draftText = "Demo text"))
        assertEquals("", afterAppKill().get(key).draftText)
    }

    @Test
    fun aPickedFileIsCopiedSoTheRestoredDraftCanStillSendIt() {
        val address = "content://media/picker/1"
        shadowOf(app.contentResolver).registerInputStream(Uri.parse(address), ByteArrayInputStream(byteArrayOf(1, 2, 3)))
        val drafts = ThreadDraftStore.forProcess()
        drafts.put(key, ThreadDraftEntry(draftText = "Look at this", attachments = listOf(picked(address))))
        val beforeCopy = afterAppKill().get(key)
        assertEquals("Look at this", beforeCopy.draftText)
        assertTrue("A dead address would block Send", beforeCopy.attachments.isEmpty())

        val again = ThreadDraftStore.forProcess().apply { put(key, ThreadDraftEntry(draftText = "Look at this", attachments = listOf(picked(address)))) }
        DurableAttachmentCopies.keepPicked(app, key, again.get(key).attachments, again)
        val deadline = System.nanoTime() + 10_000_000_000L
        while (again.get(key).attachments.single().uriString == address && System.nanoTime() < deadline) Thread.yield()

        val restored = afterAppKill().get(key).attachments.single()
        assertEquals("photo.png", restored.name)
        val file = File(requireNotNull(Uri.parse(restored.uriString).path))
        assertEquals(3L, file.length())
        assertTrue("It stays out of device backups", file.path.startsWith(app.noBackupFilesDir.path))
    }

    @Test
    fun aMessageTheOutboxHoldsDoesNotComeBackAsADraft() = runTest(UnconfinedTestDispatcher()) {
        val client = liveClient(FakeNativeClientBridge(), UnconfinedTestDispatcher(testScheduler))
        val thread = HostScopedThreadId.format(HUB, rawThread)
        val drafts = ThreadDraftStore.forProcess().apply { put(thread, ThreadDraftEntry(draftText = "Ship it")) }
        val reservation = requireNotNull(drafts.tryReserveSend(thread))
        val handOver = ThreadDraftHandOver(drafts, thread, reservation)
        assertEquals("Until then it is the only copy", "Ship it", afterAppKill().get(thread).draftText)

        // The first process again: its store still saves through the persistence it was made with.
        withContext(handOver) { client.sendMessageWithOptions(thread, "Ship it", ComposerSelection(), emptyList()) }
        assertTrue("The real client tells the draft once the message is saved", handOver.isAccepted)
        assertEquals("", afterAppKill().get(thread).draftText)

        drafts.finishSend(thread, reservation, clearDraftIfUnchanged = false)
        assertEquals("A refused message stays in the composer, also after a restart", "Ship it", afterAppKill().get(thread).draftText)
    }

    @Test
    fun aChildReportWaitingForABotIsNotThePersonsMessage() {
        ServerQueueAndHoldStore.recordFold(key, JSONObject(
            """{"queuedInputs":[
            {"inputId":"inp_child","text":"All green.","mode":"followup","source":{"kind":"child","threadId":"thr_kid"}},
            {"inputId":"inp_mine","text":"Then deploy","mode":"followup","source":{"kind":"user"},"createdBy":"user"}]}""",
        ))
        assertEquals(listOf("inp_mine"), LiveGoatBotOutbox.waiting(key, null).map { it.id })
    }

    @Test
    fun aBotMessageNobodyConfirmedOffersRetryInsteadOfWaitingForever() {
        fun shown(error: String?) = mutableListOf<GoatBotEntry>().also { entries ->
            LiveGoatBotOutbox.project(entries, listOf(OutboxMessageItem("outbox-1", key, "Hi", status = OutboxStatus.QUEUED, errorReason = error)), 1L)
        }.filterIsInstance<GoatBotEntry.User>().single().delivery
        assertEquals(GoatBotDelivery.FAILED, shown("socket reconnected before delivery ack"))
        assertEquals("A machine that is only busy is asked again", GoatBotDelivery.QUEUED, shown("rate limited"))
    }

    @Test
    fun clearedListsLoadAgainAndOnlyTheirOwnEndSavesACursor() {
        val steps = mutableListOf<String>()
        val open = mutableMapOf("env-a" to "sub-old", "env-b" to "sub-b")
        val restart = LiveGoatCoreClientCardRestart(
            knownEnvironments = { listOf("env-a", "env-b", "") }, forgetCursor = { steps += "forget $it" },
            resubscribe = { steps += "subscribe $it"; if (it == "env-a") open[it] = "sub-new" },
            currentSubscription = open::get, restarted = { steps += "restarted $it" },
        )
        fun end(env: String, sub: String, more: String = "") = restart.accepts(env, """{"type":"cards_caught_up","subId":"$sub"$more,"cursor":{"seq":9}}""")
        assertTrue("Nothing changes before a clear", end("env-a", "sub-old") && steps.isEmpty())
        restart.afterCacheClear()
        assertEquals("Every computer, not only the cleared one", listOf("forget env-a", "subscribe env-a", "forget env-b", "subscribe env-b"), steps)
        steps.clear()
        assertFalse("The old list ends late: its cursor would skip the cleared cards", end("env-a", "sub-old"))
        assertTrue(restart.accepts("env-a", """{"type":"card_changed","subId":"sub-new","card":{}}"""))
        assertTrue("A computer behind it ended, not the list", end("env-a", "sub-new", ""","machine":{"nodeId":"n"}"""))
        assertTrue(steps.isEmpty())
        assertTrue(end("env-a", "sub-new"))
        assertTrue(end("env-a", "sub-new"))
        assertEquals("Once", listOf("restarted env-a"), steps)
    }

    @Test
    fun anOldListThatEndsWhileTheSubscriptionChangesIsIgnored() {
        val open = mutableMapOf<String, String?>("env-a" to "sub-old", "env-off" to "sub-off")
        val done = mutableListOf<String>()
        lateinit var restart: LiveGoatCoreClientCardRestart
        fun end(env: String, sub: String) = restart.accepts(env, """{"type":"cards_caught_up","subId":"$sub","cursor":{"seq":9}}""")
        val during = mutableListOf<Boolean>()
        restart = LiveGoatCoreClientCardRestart(
            knownEnvironments = { listOf("env-a", "env-off") }, forgetCursor = { if (it == "env-a") during += end(it, "sub-old") },
            resubscribe = { if (it == "env-a") { open[it] = null; during += end(it, "sub-old"); open[it] = "sub-new"; during += end(it, "sub-old") } },
            currentSubscription = open::get, restarted = { done += it },
        )
        restart.afterCacheClear()
        assertEquals("Before, between and after the change", listOf(false, false, false), during)
        assertTrue(done.isEmpty())
        assertTrue("A computer that was offline may come back under the same id", end("env-off", "sub-off"))
        open["env-later"] = "sub-later"
        assertTrue("Also one that is paired after the clear", end("env-later", "sub-later"))
        assertEquals(listOf("env-off", "env-later"), done)
    }

    @Test
    fun aHeldMessageToAPairedComputerReachedThroughAHubIsShown() {
        val entry = NativeOutboxEntryRecord(
            entryId = "outbox-1", clientRequestId = "c1", environmentId = "env-hub", threadId = "t1", kind = NativeOutboxKind.THREAD_MESSAGE,
            payloadJson = """{"params":{"threadId":"t1","text":"Hi","machine":{"nodeId":"node-b","name":"B"}}}""",
            status = OutboxStatus.QUEUED, lastError = "socket reconnected before delivery ack",
        )
        fun shown(env: String, nodes: Map<String, String>) = LiveGoatCoreClientProjections.projectOutboxItems(listOf(entry), env, "t1", nodes)
        assertTrue("With Check, Resend and Discard", isDeliveryUnconfirmed(shown("env-b", mapOf("node-b" to "env-b")).single()))
        assertTrue("Not in the Hub's own thread of that id", shown("env-hub", mapOf("node-b" to "env-b")).isEmpty())
        assertEquals("A computer that is not paired keeps its node id", 1, shown("node-b", emptyMap()).size)
    }

    @Test
    fun loadingTheThreadKeepsAMessageHeldUnderAnotherComputer() = runTest(UnconfinedTestDispatcher()) {
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { req ->
            if (req.method == "read_page") {
                true to """{"lines":[{"v":1,"seq":4,"at":"2026-12-20T10:00:00Z","type":"input.accepted","text":"Earlier"}]}"""
            } else {
                false to "offline"
            }
        }
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.RELEASE, bridge = bridge, ioDispatcher = UnconfinedTestDispatcher(testScheduler), clockMs = { 1_797_768_000_000L },
        )
        val hello = """{"type":"phone_hello","environmentId":"node-b","label":"B","phoneId":"aaaaaaaaaaaaaaaaaaaaaaaaaa","hello":{"nodeId":"node-b"}}"""
        client.runtime.frames.handleInboundFrame("env-b", "sock-b", hello)
        bridge.emitChange(NativeClientChange(NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = "env-b", socketId = "sock-b", connected = true, attachmentEpoch = 1L, revision = 1L))
        // Sent while only the Hub could reach the computer, which is connected directly now.
        bridge.outbox += NativeOutboxEntryRecord(
            entryId = "outbox-1", clientRequestId = "c1", environmentId = "env-hub", threadId = "t1",
            payloadJson = """{"params":{"threadId":"t1","text":"Hi","machine":{"nodeId":"node-b","name":"B"}}}""",
            status = OutboxStatus.QUEUED, lastError = "socket reconnected before delivery ack",
        )
        client.runtime.outboxSync.loadThreadPage("env-b::t1")
        val thread = requireNotNull(client.observeThread("env-b::t1").value)
        assertEquals("The page itself loaded", 1, thread.items.size)
        assertEquals(listOf("outbox-1"), thread.outbox.map { it.id })
    }

    @Test
    fun aThreadThatWasCoveredByAnotherPageGoesOnUpdating() = runTest(UnconfinedTestDispatcher()) {
        val bridge = FakeNativeClientBridge()
        var lines = """{"v":1,"seq":4,"at":"2026-12-20T10:00:00Z","type":"input.accepted","text":"Earlier"}"""
        bridge.rpcResponder = { req -> if (req.method == "read_page") true to """{"lines":[$lines]}""" else false to "offline" }
        val live = LiveGoatCoreClient(
            penChannel = PenChannel.RELEASE, bridge = bridge, ioDispatcher = UnconfinedTestDispatcher(testScheduler), clockMs = { 1_797_768_000_000L },
        )
        bridge.emitChange(NativeClientChange(NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = "env-b", socketId = "sock-b", connected = true, attachmentEpoch = 1L, revision = 1L))
        // The app talks to the client through this gate, which keeps one flow for each thread.
        val app = CutoverGatedGoatCoreClient(
            penChannel = PenChannel.RELEASE, cutoverState = MutableStateFlow(CutoverMigrationState.NoLegacyData), underlyingProvider = { live },
            scope = backgroundScope, ioDispatcher = UnconfinedTestDispatcher(testScheduler),
        )
        val shown = app.observeThread("env-b::t1")
        backgroundScope.launch { shown.collect {} }
        app.setActiveThreadPresence("env-b", "t1")
        fun subscriptions() = bridge.wireEventLog.count { it == "subscribe:" + LiveGoatCoreClient.TOPIC_SUBSCRIBE_THREAD }
        assertEquals("Opening subscribes once", 1, subscriptions())

        // The terminal covers the thread. Its state is kept, and the host stops sending to it.
        app.clearActiveThreadPresence("env-b", "t1")
        lines += """,{"v":1,"seq":5,"at":"2026-12-20T10:01:00Z","type":"input.accepted","text":"Sent meanwhile"}"""
        app.setActiveThreadPresence("env-b", "t1")
        assertEquals(2, subscriptions())
        assertEquals("What was missed is there", 2, shown.value?.items?.size)
    }

    @Test
    fun aThreadCoveredWhileItsComputerWasOfflineGoesOnUpdatingToo() = runTest(UnconfinedTestDispatcher()) {
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { req ->
            if (req.method == "read_page") true to """{"lines":[{"v":1,"seq":4,"at":"2026-12-20T10:00:00Z","type":"input.accepted","text":"Earlier"}]}""" else false to "offline"
        }
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.RELEASE, bridge = bridge, ioDispatcher = UnconfinedTestDispatcher(testScheduler), clockMs = { 1_797_768_000_000L },
        )
        val runtime = client.runtime
        fun connect(socket: String, epoch: Long, up: Boolean = true) =
            bridge.emitChange(NativeClientChange(NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = "env-b", socketId = socket, connected = up, attachmentEpoch = epoch, revision = epoch))
        fun subscribed() = "env-b::t1" in runtime.subscribedThreads

        client.observeThread("env-b::t1")
        assertFalse("Opened offline", subscribed())
        runtime.clearActiveThreadPresence("env-b", "t1")
        connect("sock-1", 1L)
        runtime.setActiveThreadPresence("env-b", "t1")
        assertTrue("Back from the page above, now online", subscribed())

        connect("sock-1", 1L, up = false)
        runtime.clearActiveThreadPresence("env-b", "t1")
        runtime.setActiveThreadPresence("env-b", "t1")
        runtime.clearActiveThreadPresence("env-b", "t1")
        connect("sock-2", 2L)
        runtime.setActiveThreadPresence("env-b", "t1")
        assertTrue("Also after a return while it was offline", subscribed())
    }

    @Test
    fun aBotChatThatWasCoveredKeepsItsOwnSubscriptionAndPages() = runTest(UnconfinedTestDispatcher()) {
        val bridge = FakeNativeClientBridge()
        var pages = 0
        bridge.rpcResponder = { req -> if (req.method == "read_page") pages++; false to "offline" }
        val runtime = LiveGoatCoreClient(
            penChannel = PenChannel.RELEASE, bridge = bridge, ioDispatcher = UnconfinedTestDispatcher(testScheduler), clockMs = { 1_797_768_000_000L },
        ).runtime
        bridge.emitChange(NativeClientChange(NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = "env-b", socketId = "sock-b", connected = true, attachmentEpoch = 1L, revision = 1L))
        fun subscriptions() = bridge.wireEventLog.count { it == "subscribe:" + LiveGoatCoreClient.TOPIC_SUBSCRIBE_THREAD }
        fun coverAndReturn(thread: String) {
            runtime.setActiveThreadPresence("env-b", thread)
            runtime.clearActiveThreadPresence("env-b", thread)
            runtime.setActiveThreadPresence("env-b", thread)
        }
        // LiveGoatBotFullService.ensureThreadLoaded, for a bot behind a Hub and for one on this computer.
        runtime.threadFlows["env-b::far"] = MutableStateFlow(runtime.defaultThreadSnapshot("env-b::far"))
        runtime.subscribeOnHost("bot-thread:env-b::far", "env-b", LiveGoatCoreClient.TOPIC_SUBSCRIBE_THREAD, JSONObject().put("threadId", "far"))
        coverAndReturn("far")
        assertEquals("A second one would show every streamed word twice", 1, subscriptions())

        runtime.threadFlows["env-b::near"] = MutableStateFlow(runtime.defaultThreadSnapshot("env-b::near"))
        runtime.subscribeForScreen(HostScopedThreadId("env-b", "near"), loadInitialPage = false)
        coverAndReturn("near")
        assertEquals("It goes on from its last line", 3, subscriptions())
        assertEquals("Its older pages stay", 0, pages)
    }

    @Test
    fun aChangedFilesCardOpensItsOwnTurn() {
        val client = PreviewGoatCoreClient()
        val ref = GoatThreadRef(env, rawThread)
        assertEquals("run_7", resolveThreadReviewArgs(GoatRoute.ThreadReview(ref, turnRunId = "run_7"), client).turnRunId)
        assertNull(resolveThreadReviewArgs(GoatRoute.ThreadReview(ref), client).turnRunId)
    }

    @Test
    fun textAndCodeSizeStartAtTwelve() {
        assertEquals(12..22, SettingsAppearanceModel.TEXT_SIZE_RANGE)
        assertEquals(12..18, SettingsAppearanceModel.CODE_SIZE_RANGE)
        assertEquals(GoatTextAppearance(textSizePt = 12).textScale, GoatTextAppearance(textSizePt = 11).textScale, 0f)
    }

    @Test
    fun theComposerShowsNoContextRing() {
        val page = """{"page":{"lines":[{"seq":5,"type":"run.finished","at":"2026-12-22T00:00:00Z","tokenUsage":{"usedTokens":50,"maxTokens":100}}],"hasMore":false}}"""
        assertEquals("The thread did report its usage", 0.5f, requireNotNull(parseStoredUsagePage(page)?.reading?.usage?.fraction), 0.01f)
        mounted(HostClient(snapshot(), answer = { method -> page.takeIf { method == "read_page" } })) {
            assertNotNull("The composer is on screen: ${shown()}", findContaining("ttach"))
            assertNull(findContaining("context used"))
        }
    }

    @Test
    fun aDraftIsNotForgottenBecauseOtherThreadsWereOpened() {
        val drafts = ThreadDraftStore.forProcess()
        drafts.put(key, ThreadDraftEntry(draftText = "Still writing"))
        repeat(80) { drafts.put("env::opened-$it", ThreadDraftEntry(expandedRunFoldIds = setOf("fold"))) }
        drafts.put("env::other", ThreadDraftEntry(draftText = "Another"))
        assertEquals("Still writing", drafts.get(key).draftText)
        val restored = afterAppKill()
        assertEquals(listOf("Still writing", "Another"), listOf(key, "env::other").map { restored.get(it).draftText })
    }

    @Test
    fun theComposerHandsItsDraftOverWithTheMessage() = runTest(UnconfinedTestDispatcher()) {
        var savedAtHandOver: String? = null
        val drafts = ThreadDraftStore.forProcess().apply { put(key, ThreadDraftEntry(draftText = "Ship it")) }
        val host = HostClient(snapshot())
        val client = object : GoatCoreClient by host {
            override suspend fun sendMessageWithOptions(
                threadId: String, text: String, selection: ComposerSelection, attachments: List<ComposerAttachment>,
            ): CoreActionResult {
                requireNotNull(currentCoroutineContext()[ThreadDraftHandOver]).onOutboxAccepted()
                savedAtHandOver = ThreadDraftStore.createSharedPreferencesPersistence(app).loadAll()[key]?.draftText
                return CoreActionResult.Accepted
            }
        }
        val model = ThreadViewModel(threadId = key, coreClient = client, scope = backgroundScope, draftStore = drafts)
        backgroundScope.launch { model.uiState.collect {} }
        testScheduler.runCurrent()
        model.sendMessage()
        testScheduler.runCurrent()
        assertNull("Nothing is left to come back while the host has not answered yet", savedAtHandOver)
        assertEquals("", drafts.get(key).draftText)
    }

    @Test
    fun newTerminalOpensThePickerWithoutAnyThread() {
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry().apply { register(GoatRouteName.ThreadTerminal) {} })
        var open: (() -> Unit)? = null
        val controller = Robolectric.buildActivity(MainActivity::class.java).setup()
        try {
            controller.get().setContent { open = rememberLazyWorkspaceComposerHooks(navigator, PreviewGoatCoreClient(), "env-1").openTerminalLauncher }
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(300))
            requireNotNull(open).invoke()
        } finally {
            controller.pause().stop().destroy()
        }
        assertEquals(GoatRoute.ThreadTerminal(GoatThreadRef("env-1", ""), GoatTerminalTarget.New), navigator.stack.last().route)
    }
}
