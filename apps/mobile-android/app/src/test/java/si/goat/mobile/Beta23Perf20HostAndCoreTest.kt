package si.goat.mobile

import java.util.concurrent.ConcurrentHashMap
import androidx.compose.runtime.CompositionLocalProvider
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.withTimeoutOrNull
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientBridge
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.ffi.NativeOutboxEntryRecord
import si.goat.mobile.core.ffi.NativeOutboxKind
import si.goat.mobile.core.models.BotRunStatus
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.NewTaskProjectRef
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientFrames
import si.goat.mobile.core.rpc.OutboxCopy
import si.goat.mobile.core.rpc.ThreadListOrder
import si.goat.mobile.core.storage.CutoverPairedMachineRecord
import si.goat.mobile.core.storage.CutoverPairedMachineStore
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.inbox.InboxApprovalRequestKind
import si.goat.mobile.features.inbox.InboxQuestionAnswer
import si.goat.mobile.features.inbox.InboxQueueClient
import si.goat.mobile.features.inbox.InboxQueueItem
import si.goat.mobile.features.inbox.InboxQueueKind
import si.goat.mobile.features.inbox.InboxQueueSnapshot
import si.goat.mobile.features.inbox.InboxRequestRef
import si.goat.mobile.features.threads.OutboxStatus
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.detail.ThreadChildApprovalsController
import si.goat.mobile.features.threads.detail.ThreadDetailScreen
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.features.threads.detail.ThreadOperationsController
import si.goat.mobile.features.threads.detail.ThreadViewModel
import si.goat.mobile.features.threads.detail.dismissSavedNotice
import si.goat.mobile.features.threads.detail.threadHeaderSource
import si.goat.mobile.features.threads.newtask.NewTaskQueuedStart
import si.goat.mobile.features.threads.newtask.NewTaskRuntime
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.preview.PreviewGoatCoreClient

/** Card work with twenty busy hosts, removed computers, and saved messages and answers (PERF-02/03/07/08, E2E-03/04/10/21/29). */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta23Perf20HostAndCoreTest {
    private val hub = "env-hub"
    private val thread = HostScopedThreadId.format(hub, "thr-1")

    // ---- PERF-02: one text per card ----

    @Test
    fun repeatedCardsAreComparedWithoutCopyingThem() = runTest {
        val frames = cardFrames(this, MutableStateFlow(workspace()))
        val raw = cards((1..200).map { card("t-$it", "Thread $it", "note" to "x".repeat(2_000)) })
        frames.handleInboundFrame(hub, "s", raw)
        repeat(3) { frames.handleInboundFrame(hub, "s", raw); JSONObject(raw) }
        val parse = allocated { JSONObject(raw) }
        val frame = allocated { frames.handleInboundFrame(hub, "s", raw) }
        assertTrue("200 repeated cards took ${frame - parse} bytes beyond parsing", frame - parse < 200 * 300L)
    }

    @Test
    fun aChangedCardIsCopiedOnce() = runTest {
        val frames = cardFrames(this, MutableStateFlow(workspace()))
        val size = 100_000
        fun raw(n: Int) = """{"type":"card_changed","card":${card("t-1", "Thread $n", "note" to "x".repeat(size))}}"""
        repeat(4) { frames.handleInboundFrame(hub, "s", raw(it)); JSONObject(raw(it)) }
        val next = raw(9)
        val parse = allocated { JSONObject(next) }
        val frame = allocated { frames.handleInboundFrame(hub, "s", next) }
        assertTrue("One changed card of $size bytes took ${frame - parse} bytes beyond parsing", frame - parse < size * 5L / 2)
    }

    @Test
    fun aCardIsReadFromItsOwnPartOfTheFrame() = runTest {
        val ws = MutableStateFlow(workspace())
        val frames = cardFrames(this, ws)
        val odd = card("t-1", "Quote \" brace } bracket ]", "machineNote" to "{\"cards\":[]}")
        frames.handleInboundFrame(hub, "s", """{ "subId" : "a,b" , "cards" : [ $odd , ${card("t-2", "Second")} ] , "type":"cards_changed" }""")
        settle()
        assertEquals(listOf("Quote \" brace } bracket ]", "Second"), ws.value.threads.sortedBy { it.id }.map { it.title })
        frames.handleInboundFrame(hub, "s", """{"type":"cards_caught_up","cursor":{"epoch":"e","cardSeq":3}}""")
        settle()
        val saved = JSONObject(frames.persistableCardsBaselineJson(hub)!!).getJSONArray("cards")
        assertEquals(setOf("t-1", "t-2"), (0 until saved.length()).mapTo(HashSet()) { saved.getJSONObject(it).getString("id") })
    }

    // ---- PERF-03: the list while no screen shows it ----

    @Test
    fun aHiddenListIsBuiltAtMostOnceASecond() = runTest {
        val ws = MutableStateFlow(workspace())
        val frames = cardFrames(this, ws)
        repeat(40) {
            frames.handleInboundFrame("env-${it % 20}", "s", one(card("t-1", "Turn $it")))
            advanceTimeBy(100)
        }
        assertTrue("${frames.publishCardsCount.get()} passes in 4 s", frames.publishCardsCount.get() in 1L..5L)
        advanceTimeBy(1_100)
        assertEquals("The last change is not lost", "Turn 39", ws.value.threads.single { it.environmentId == "env-19" }.title)
    }

    @Test
    fun cardListMarkersDoNotBreakTheIntervalOfAHiddenList() = runTest {
        val frames = cardFrames(this, MutableStateFlow(workspace()))
        repeat(40) {
            frames.handleInboundFrame(hub, "s", one(card("t-1", "Turn $it")))
            frames.handleInboundFrame(hub, "s", """{"type":"cards_caught_up","cursor":{"epoch":"e","cardSeq":$it}}""")
            advanceTimeBy(200)
        }
        assertTrue("${frames.publishCardsCount.get()} passes in 8 s", frames.publishCardsCount.get() in 1L..10L)
    }

    @Test
    fun aShownListKeepsItsPaceAndCatchesUpAtOnce() = runTest {
        val ws = MutableStateFlow(workspace())
        val frames = cardFrames(this, ws)
        frames.handleInboundFrame(hub, "s", one(card("t-1", "First")))
        advanceTimeBy(300)
        frames.handleInboundFrame(hub, "s", one(card("t-1", "While hidden")))
        advanceTimeBy(50)
        assertEquals("First", ws.value.threads.single().title)
        val list = backgroundScope.launch { frames.threadsListMetadata.collect {} }
        runCurrent()
        assertEquals("The list opens with the newest cards", "While hidden", ws.value.threads.single().title)
        val before = frames.publishCardsCount.get()
        repeat(10) { frames.handleInboundFrame(hub, "s", one(card("t-1", "Shown $it"))); advanceTimeBy(100) }
        assertTrue("A shown list keeps the 250 ms pace", frames.publishCardsCount.get() - before >= 3)
        list.cancelAndJoin()
    }

    @Test
    fun theOpenThreadAndApprovalsDoNotWaitForTheHiddenList() = runTest {
        val ws = MutableStateFlow(workspace())
        val open = MutableStateFlow<ThreadDetailSnapshot?>(null)
        val flows = ConcurrentHashMap<String, MutableStateFlow<ThreadDetailSnapshot?>>().apply { put(HostScopedThreadId.format(hub, "open"), open) }
        val frames = cardFrames(this, ws, flows)
        backgroundScope.launch { open.collect {} }
        frames.handleInboundFrame(hub, "s", cards(listOf(card("open", "Open", at = 1), card("other", "Other", at = 2), card("asks", "Asks", at = 3))))
        advanceTimeBy(300)
        val passes = frames.publishCardsCount.get()
        fun title(id: String) = ws.value.threads.single { it.id == HostScopedThreadId.format(hub, id) }.title

        frames.handleInboundFrame(hub, "s", cards(listOf(card("open", "Open 2", at = 9), card("other", "Other 2", at = 2))))
        runCurrent()
        assertEquals("Open 2", title("open"))
        assertEquals("Other", title("other"))
        assertEquals("It moved to its place", "Open 2", ws.value.threads.first().title)

        frames.handleInboundFrame(hub, "s", one(card("asks", "Asks", "status" to "needs_you", at = 3)))
        runCurrent()
        assertTrue(ws.value.threads.single { it.title == "Asks" }.needsAttention)
        frames.handleInboundFrame(hub, "s", one(card("new", "New worker", "status" to "needs_you", at = 4)))
        runCurrent()
        assertTrue("A thread that asks at once is added", ws.value.threads.any { it.title == "New worker" && it.needsAttention })
        assertTrue(HostScopedThreadId.format(hub, "new") in frames.threadsListMetadata.value)
        frames.handleInboundFrame(hub, "s", one(card("asks", "Asks", at = 3)))
        runCurrent()
        assertFalse("An answered request goes at once", ws.value.threads.single { it.title == "Asks" }.needsAttention)
        assertEquals("None of these built the whole list", passes, frames.publishCardsCount.get())

        advanceTimeBy(1_100)
        assertEquals("Other 2", title("other"))
        assertEquals(listOf("Open 2", "New worker", "Asks", "Other 2"), ws.value.threads.map { it.title })
    }

    @Test
    fun aThreadThatFillsTheWindowHidesTheList() = runTest {
        val frames = cardFrames(this, MutableStateFlow(workspace()))
        backgroundScope.launch { frames.threadsListMetadata.collect {} }
        runCurrent()
        val visibility = frames.cardsStore.listVisibility
        assertFalse(visibility.isHidden)
        val cover = visibility.cover()
        assertTrue(visibility.isHidden)
        cover.close(); cover.close()
        assertFalse("Closing twice counts once", visibility.isHidden)
    }

    @Test
    fun theOrderIsKeptUntilAKeyChanges() {
        val order = ThreadListOrder()
        fun row(id: String, at: Long, title: String = id, pinned: Boolean = false) = summary(id).copy(updatedEpochMs = at, title = title, isPinned = pinned)
        val a = row("a", 1); val b = row("b", 3); val c = row("c", 2)
        val first = order.order(listOf(a, b, c))
        assertEquals(listOf("b", "c", "a"), first.map { it.title })
        assertSame("Nothing changed", first, order.order(listOf(a, b, c)))
        assertEquals(listOf("b", "c 2", "a"), order.order(listOf(a, b, row("c", 2, "c 2"))).map { it.title })
        assertEquals("Only the first pass sorted", 1L, order.sortCount.get())
        assertEquals(listOf("a", "b", "c"), order.order(listOf(row("a", 1, pinned = true), b, c)).map { it.title })
        assertEquals(2L, order.sortCount.get())
        assertEquals(listOf("d", "a", "b", "c"), ThreadListOrder.place(order.order(listOf(row("a", 1, pinned = true), b, c)), listOf(row("d", 0, pinned = true).copy(updatedEpochMs = 9))).map { it.title })
    }

    // ---- PERF-07 and PERF-08: the open thread ----

    @Test
    fun theOpenThreadGetsItsOwnCardsAsTheyWereParsed() = runTest(UnconfinedTestDispatcher()) {
        val client = LiveGoatCoreClient(PenChannel.RELEASE, bridge = FakeNativeClientBridge(), ioDispatcher = Dispatchers.Unconfined)
        val operations = ThreadOperationsController(client, thread, GoatThreadRef(hub, "thr-1"), backgroundScope, {}, readStoredCard = { null })
        val screen = backgroundScope.launch { operations.run() }
        val waiting = """"providerWait":{"state":"silent","runId":"run-1","since":"2026-12-22T09:00:00Z"}"""
        client.runtime.frames.handleInboundFrame(hub, "s", """{"type":"cards_changed","cards":[{"id":"thr-2","appliedSeq":9},{"id":"thr-1","appliedSeq":4,$waiting}]}""")
        assertEquals("No second reading of the frame is needed", 4L, operations.card.value?.appliedSeq)
        assertNotNull(operations.card.value?.providerWait)
        client.runtime.frames.handleInboundFrame(hub, "s", """{"type":"card_changed","card":{"id":"thr-1","appliedSeq":5,"machine":{"nodeId":"another-computer","name":"B"}}}""")
        assertEquals("The same id on another computer is another thread", 4L, operations.card.value?.appliedSeq)
        screen.cancelAndJoin()
        client.runtime.frames.handleInboundFrame(hub, "s", """{"type":"card_changed","card":{"id":"thr-1","appliedSeq":6}}""")
        assertEquals("A closed screen reads nothing", 4L, operations.card.value?.appliedSeq)
    }

    @Test
    fun childApprovalsReadNothingWhileNoScreenShowsThem() = runTest(UnconfinedTestDispatcher()) {
        val client = InboxClient()
        val approvals = ThreadChildApprovalsController("$hub::parent", client, backgroundScope)
        assertEquals("Nothing is read before the screen shows it", 0, client.queue.subscriptionCount.value)
        assertEquals("r1", approvals.requests.value.single().ref.requestId)
        val screen = backgroundScope.launch { approvals.requests.collect {} }
        assertEquals(1, client.queue.subscriptionCount.value)
        client.queue.value = InboxQueueSnapshot()
        assertTrue(approvals.requests.value.isEmpty())
        screen.cancelAndJoin()
        advanceTimeBy(6_000)
        assertEquals("It stops after the screen is gone", 0, client.queue.subscriptionCount.value)
    }

    @Test
    fun theHeaderKeepsOnlyWhatItsThreadNeeds() {
        val ref = GoatThreadRef(hub, "side")
        val base = PreviewGoatCoreClient().workspace.value
        val bot = base.bots.first().copy(sessionThreadId = "bot-session", rosterEnvironmentId = hub, status = BotRunStatus.IDLE)
        val metadata = mapOf(
            "$hub::side" to ThreadListItemMetadata(threadId = "$hub::side", environmentId = hub, sideChatOfThreadId = "main", isSideChat = true),
            "$hub::main" to ThreadListItemMetadata(threadId = "$hub::main", environmentId = hub),
            "$hub::noise" to ThreadListItemMetadata(threadId = "$hub::noise", environmentId = hub),
        )
        val host = base.hosts.first().copy(id = hub)
        val full = base.copy(
            threads = listOf(summary("side"), summary("main"), summary("noise")), hosts = listOf(host, host.copy(id = "other")),
            bots = listOf(bot, bot.copy(id = "elsewhere", rosterEnvironmentId = "other")),
        )
        val before = threadHeaderSource(ref, full, metadata)
        assertEquals(listOf("$hub::side", "$hub::main"), before.workspace.threads.map { it.id })
        assertEquals(setOf("$hub::side", "$hub::main"), before.metadata.keys)
        assertEquals(listOf(hub), before.workspace.hosts.map { it.id })
        assertEquals(listOf(bot.id), before.workspace.bots.map { it.id })
        val noisy = full.copy(
            threads = full.threads.map { if (it.id == "$hub::noise") it.copy(title = "Busy") else it }, needsYouCount = 7,
            hosts = full.hosts.map { if (it.id == "other") it.copy(name = "Renamed") else it },
        )
        assertEquals("Another thread's change is not the header's", before, threadHeaderSource(ref, noisy, metadata - "$hub::noise"))
        val renamed = full.copy(threads = full.threads.map { if (it.id == "$hub::main") it.copy(title = "Renamed") else it })
        assertNotEquals(before, threadHeaderSource(ref, renamed, metadata))
    }

    // ---- E2E-04 and E2E-29: a removed computer ----

    @Test
    fun removingAComputerForgetsWhatWaitedForIt() = runTest {
        val app = RuntimeEnvironment.getApplication()
        val bridge = QueueBridge()
        val client = client(bridge, UnconfinedTestDispatcher(testScheduler), app)
        assertTrue(client.sendMessage(thread, "Old message") is CoreActionResult.QueuedOffline)
        client.respondToInlineApproval(thread, "req-1", approve = true)
        // On its way when the connection went: the outbox refuses to cancel this one.
        bridge.fake.outbox.add(NativeOutboxEntryRecord("outbox-sending", "crq-sending", hub, "thr-9", "{}", OutboxStatus.SENDING))
        bridge.fake.outbox.add(NativeOutboxEntryRecord("outbox-other", "crq-other", "env-other", "thr-1", "{}", OutboxStatus.QUEUED))
        val drafts = ThreadDraftStore.forProcess()
        drafts.mutate(thread) { it.copy(draftText = "Unsent") }
        drafts.mutate("env-other::thr-1") { it.copy(draftText = "Keep") }
        val tasks = NewTaskRuntime.of(app).store
        tasks.update("task-old") { it.copy(project = NewTaskProjectRef(hub, "p"), text = "Start", queued = NewTaskQueuedStart(1, "m")) }
        tasks.update("task-keep") { it.copy(project = NewTaskProjectRef("env-other", "p"), text = "Keep") }
        client.runtime.threadFlows[thread] = MutableStateFlow(client.runtime.defaultThreadSnapshot(thread).copy(title = "Cached"))

        assertEquals(CoreActionResult.Accepted, client.removeHost(hub))

        assertEquals("Only the other computer's message is left", listOf("outbox-other"), bridge.fake.outbox.map { it.entryId })
        assertEquals("", drafts.get(thread).draftText)
        assertEquals("Keep", drafts.get("env-other::thr-1").draftText)
        assertFalse(thread in ThreadDraftStore.defaultPersistence!!.loadAll())
        assertEquals(setOf("task-keep"), tasks.all.value.keys - tasks.all.value.keys.filterNot { it.startsWith("task-") }.toSet())
        assertNull("Its saved thread is gone", client.runtime.threadFlows[thread])
    }

    // ---- E2E-03, E2E-10 and E2E-21: saved messages and answers ----

    @Test
    fun aCancelTheOutboxRefusesIsReported() = runTest {
        val bridge = QueueBridge()
        val client = client(bridge, UnconfinedTestDispatcher(testScheduler))
        val queued = client.sendMessage(thread, "Hello") as CoreActionResult.QueuedOffline
        bridge.fake.outbox[0] = bridge.fake.outbox[0].copy(status = OutboxStatus.SENDING)
        assertTrue(client.cancelOutboxItem(thread, queued.outboxId) is CoreActionResult.Rejected)
        assertEquals("It is still there", 1, bridge.fake.outbox.size)
        bridge.fake.outbox[0] = bridge.fake.outbox[0].copy(status = OutboxStatus.QUEUED)
        assertEquals(CoreActionResult.Accepted, client.cancelOutboxItem(thread, queued.outboxId))
        assertTrue(client.cancelOutboxItem(thread, queued.outboxId) is CoreActionResult.Rejected)
    }

    @Test
    fun aSavedReplyIsQueuedWhenTheComputerDoesNotAnswerInTime() = runTest {
        val bridge = QueueBridge()
        val client = client(bridge, UnconfinedTestDispatcher(testScheduler))
        connect(bridge, 1)
        // NotificationReplyActionReceiver gives a reply 10 seconds and says that it failed after that.
        val result = withTimeoutOrNull(10_000) { client.sendMessage(thread, "On my way") }
        assertTrue("Got $result", result is CoreActionResult.QueuedOffline)
        assertEquals(1, bridge.fake.outbox.size)
        val sent = bridge.fake.sentRpcs.single { it.method == "send_input" }
        bridge.fake.emitChange(NativeClientChange(revision = 99, kind = NativeChangeKind.RPC_RESPONSE_RECEIVED, environmentId = hub, requestId = sent.requestId, method = sent.method, ok = true, resultJson = "{}"))
        runCurrent()
        assertTrue("The delivery went on without the caller", bridge.fake.outbox.isEmpty())
    }

    @Test
    fun aSavedReplyIsQueuedWhenSendingBreaks() = runTest {
        val bridge = QueueBridge()
        val client = client(bridge, UnconfinedTestDispatcher(testScheduler))
        connect(bridge, 1)
        bridge.takeError = IllegalStateException("stale socket_generation")
        assertTrue(client.sendMessage(thread, "On my way") is CoreActionResult.QueuedOffline)
    }

    @Test
    fun anAnswerThatCouldNotBeSavedIsNotCalledQueued() = runTest {
        val bridge = QueueBridge().apply { canSave = false }
        val client = client(bridge, UnconfinedTestDispatcher(testScheduler))
        assertTrue(client.respondToInlineApproval(thread, "req-1", approve = true) is CoreActionResult.Rejected)
    }

    @Test
    fun aRefusedSavedApprovalIsReportedAndLetsTheThreadGoOn() = runTest {
        val bridge = QueueBridge()
        val client = client(bridge, UnconfinedTestDispatcher(testScheduler))
        assertTrue(client.respondToInlineApproval(thread, "req-1", approve = true) is CoreActionResult.QueuedOffline)
        assertTrue(client.sendMessage(thread, "Then do this") is CoreActionResult.QueuedOffline)
        val said = mutableListOf<String>()
        val operations = ThreadOperationsController(client, thread, GoatThreadRef(hub, "thr-1"), backgroundScope, said::add, readStoredCard = { null })
        val screen = backgroundScope.launch { operations.run() }
        runCurrent()

        connect(bridge, 1)
        runCurrent()
        assertFalse("The message waits for the answer before it", bridge.fake.sentRpcs.any { it.method == "send_input" })
        bridge.fake.rpcResponder = { true to "{}" }
        val answer = bridge.fake.sentRpcs.single { it.method == "resolve_request" }
        bridge.fake.emitChange(NativeClientChange(revision = 50, kind = NativeChangeKind.RPC_RESPONSE_RECEIVED, environmentId = hub, requestId = answer.requestId, method = answer.method, ok = false, errorCodeText = "request_not_found", errorMessage = "Already answered"))
        runCurrent()

        assertTrue("The next message was sent", bridge.fake.sentRpcs.any { it.method == "send_input" && "Then do this" in it.paramsJson })
        assertTrue("Nothing is left behind", bridge.fake.outbox.isEmpty())
        assertEquals("The refusal is said once: $said", 1, said.count { "Already answered" in it })
        screen.cancelAndJoin()
        backgroundScope.launch { operations.run() }
        runCurrent()
        assertEquals("Not again when the thread is opened again", 1, said.count { "Already answered" in it })
    }

    @Test
    fun anApprovalThatFailedBeforeDoesNotHoldTheThread() = runTest {
        val bridge = QueueBridge()
        bridge.fake.rpcResponder = { true to "{}" }
        bridge.fake.outbox.add(NativeOutboxEntryRecord("approval-old", "crq-old", hub, "thr-1", """{"rpcMethod":"resolve_request","params":{"threadId":"thr-1","requestId":"req-0"}}""", OutboxStatus.FAILED, NativeOutboxKind.OFFLINE_APPROVAL, "after max delivery attempts exhausted"))
        val client = client(bridge, UnconfinedTestDispatcher(testScheduler))
        client.sendMessage(thread, "Waiting behind it")
        connect(bridge, 1)
        runCurrent()
        assertTrue(bridge.fake.sentRpcs.any { it.method == "send_input" })
        assertTrue(bridge.fake.outbox.isEmpty())
    }

    @Test
    fun aRoundWhoseConnectionEndedSendsNothingMore() = runTest {
        val bridge = QueueBridge()
        val client = client(bridge, UnconfinedTestDispatcher(testScheduler))
        client.sendMessage(thread, "First")
        client.sendMessage(HostScopedThreadId.format(hub, "thr-2"), "Second")
        connect(bridge, 1)
        runCurrent()
        val first = bridge.fake.sentRpcs.single { it.method == "send_input" }
        // The computer comes back on a new connection while the first message still has no answer.
        client.runtime.attachedSockets[hub] = client.runtime.attachedSockets.getValue(hub).copy(socketId = "sock-new", attachmentEpoch = 2)
        bridge.fake.emitChange(NativeClientChange(revision = 60, kind = NativeChangeKind.RPC_RESPONSE_RECEIVED, environmentId = hub, requestId = first.requestId, method = first.method, ok = true, resultJson = "{}"))
        runCurrent()
        assertEquals("The second message waits for the next round", 1, bridge.fake.sentRpcs.count { it.method == "send_input" })
        assertEquals(listOf(OutboxStatus.QUEUED), bridge.fake.outbox.map { it.status })
    }

    // ---- Live QA: the notice after sending in airplane mode ----

    @Test
    fun theSavedNoticeIsInTheLanguageOfThePhone() = runTest {
        val client = client(QueueBridge(), UnconfinedTestDispatcher(testScheduler))
        val before = java.util.Locale.getDefault()
        try {
            java.util.Locale.setDefault(java.util.Locale.KOREAN)
            val korean = (client.sendMessage(thread, "안녕") as CoreActionResult.QueuedOffline).message
            assertTrue(korean, korean.any { it in '가'..'힣' })
            java.util.Locale.setDefault(java.util.Locale.ENGLISH)
            val english = (client.sendMessage(thread, "Hi") as CoreActionResult.QueuedOffline).message
            assertFalse(english, "outbox" in english || "host" in english)
        } finally {
            java.util.Locale.setDefault(before)
        }
    }

    @Test
    fun theSavedNoticeGoesWhenItsMessageIsDelivered() = runTest {
        val bridge = QueueBridge()
        val client = client(bridge, UnconfinedTestDispatcher(testScheduler))
        val shown = MutableStateFlow<String?>(null)
        backgroundScope.launch { dismissSavedNotice(client, thread, shown) { shown.value = null } }
        runCurrent()
        shown.value = (client.sendMessage(thread, "Hi") as CoreActionResult.QueuedOffline).message
        advanceTimeBy(60_000)
        assertTrue("It stays while the message waits", OutboxCopy.saysSaved(shown.value))
        bridge.fake.rpcResponder = { true to "{}" }
        connect(bridge, 1)
        runCurrent()
        assertTrue(bridge.fake.outbox.isEmpty())
        assertNull("It goes with the delivery", shown.value)
        shown.value = "Host refused this."
        runCurrent()
        assertEquals("Other messages stay", "Host refused this.", shown.value)
    }

    @Test
    fun theThreadScreenCoversTheListAndDropsTheSavedNoticeAfterDelivery() {
        val bridge = QueueBridge()
        val client = client(bridge, Dispatchers.Unconfined)
        val list = CoroutineScope(Dispatchers.Unconfined).launch { client.runtime.frames.threadsListMetadata.collect {} }
        val visibility = client.runtime.frames.cardsStore.listVisibility
        assertFalse(visibility.isHidden)
        val drafts = ThreadDraftStore(persistence = null).apply { mutate(thread) { it.copy(draftText = "Fly") } }
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())
        val screen = Beta22TestScreen {
            GoatNativeTheme {
                CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                    ThreadDetailScreen(threadId = "thr-1", coreClient = client, onNavigateBack = null, draftStore = drafts, threadRef = GoatThreadRef(hub, "thr-1"))
                }
            }
        }
        try {
            screen.settle()
            assertTrue("The thread fills the window", visibility.isHidden)
            val send = listOf("Queue message", "Send message").first(screen::has)
            screen.click(send)
            screen.settleUntil { screen.has("Waiting for connection") }
            assertTrue("The message says that it waits: ${screen.texts()}", screen.has("Waiting for connection"))
            assertFalse("Nothing says it a second time", screen.has(OutboxCopy.messageSaved()))
            bridge.fake.rpcResponder = { true to "{}" }
            connect(bridge, 1)
            screen.settleUntil { !screen.has("Waiting for connection") }
            assertTrue(bridge.fake.sentRpcs.any { it.method == "send_input" && "Fly" in it.paramsJson })
            assertFalse("It goes with the delivery", screen.has("Waiting for connection"))
        } finally {
            screen.close()
            list.cancel()
        }
        assertTrue("Closed screens leave no cover behind", visibility.isHidden) // The reader above ended too.
        val again = CoroutineScope(Dispatchers.Unconfined).launch { client.runtime.frames.threadsListMetadata.collect {} }
        assertFalse(visibility.isHidden)
        again.cancel()
    }

    // ---- Fixtures ----

    @Test
    fun aThreadKeptUnderAnotherPageDoesNotCountAsTheList() = runTest {
        val client = client(QueueBridge(), UnconfinedTestDispatcher(testScheduler))
        val visibility = client.runtime.frames.cardsStore.listVisibility
        val session = CoroutineScope(SupervisorJob() + UnconfinedTestDispatcher(testScheduler))
        ThreadViewModel(threadId = thread, coreClient = client, scope = session)
        val screen = launch { ThreadOperationsController(client, thread, GoatThreadRef(hub, "thr-1"), session, {}).run() }
        runCurrent()
        assertTrue("An open thread is not the list", visibility.isHidden)
        screen.cancelAndJoin()
        assertTrue("Nor is one that waits under another page", visibility.isHidden)
        val list = launch { client.runtime.frames.threadsListMetadata.collect {} }
        runCurrent()
        assertFalse("The list beside it still counts", visibility.isHidden)
        list.cancelAndJoin()
        session.cancel()
    }

    @Test
    fun changesOnlyInTheDetailsOfCardsWaitForTheHiddenListToo() = runTest {
        val frames = cardFrames(this, MutableStateFlow(workspace()))
        frames.handleInboundFrame(hub, "s", one(card("t-1", "Same")))
        advanceTimeBy(300)
        val seen = LinkedHashSet<Any?>()
        repeat(40) {
            frames.handleInboundFrame(hub, "s", one(card("t-1", "Same").put("workspace", JSONObject().put("branch", "branch-$it"))))
            advanceTimeBy(100)
            seen += frames.threadsListMetadata.value.values.single()
        }
        assertTrue("The details do change: ${seen.size}", seen.size >= 3)
        assertTrue("${seen.size} versions in 4 s", seen.size <= 6)
    }

    private val studio = "env-studio"
    private val studioNode = "studionode".padEnd(26, 'b')

    private fun relayed(id: String, nodeId: String) = NativeOutboxEntryRecord(
        "outbox-$id", "crq-$id", hub, "thr-$id",
        """{"rpcMethod":"send_input","params":{"threadId":"thr-$id","text":"Hi","machine":{"nodeId":"$nodeId","name":"Studio"}}}""", OutboxStatus.QUEUED,
    )

    @Test
    fun removingAComputerForgetsWhatWaitedForItUnderAHub() = runTest {
        val bridge = QueueBridge()
        val client = client(bridge, UnconfinedTestDispatcher(testScheduler), others = mapOf(studio to studioNode))
        bridge.fake.outbox += listOf(relayed("studio", studio), relayed("third", "thirdnode"), relayed("own", studio).copy(entryId = "outbox-own", payloadJson = "{}"))

        assertEquals(CoreActionResult.Accepted, client.removeHost(studio))

        assertEquals(listOf("outbox-third", "outbox-own"), bridge.fake.outbox.map { it.entryId })
    }

    @Test
    fun removingAHubKeepsMessagesForComputersThatAreStillPaired() = runTest {
        val bridge = QueueBridge()
        val client = client(bridge, UnconfinedTestDispatcher(testScheduler), others = mapOf(studio to studioNode))
        val tried = relayed("tried", studio).copy(lastError = "Request 'send_input' timed out.")
        val unsure = relayed("unsure", studio).copy(lastError = "socket reconnected before delivery ack")
        bridge.attempted += listOf(tried.clientRequestId, unsure.clientRequestId)
        bridge.fake.outbox += listOf(relayed("studio", studio), tried, unsure, relayed("third", "thirdnode"))

        assertEquals(CoreActionResult.Accepted, client.removeHost(hub))

        assertEquals("They may have arrived, so they are not sent with a new id", listOf(tried, unsure), bridge.fake.outbox.filter { it.environmentId == hub })
        val moved = bridge.fake.outbox.filter { it.environmentId == studio }
        assertEquals(listOf("thr-studio"), moved.map { it.threadId })
        for (message in moved) {
            val params = JSONObject(message.payloadJson).getJSONObject("params")
            assertEquals("Hi", params.getString("text"))
            assertFalse("It goes straight to that computer now", params.has("machine"))
        }
        assertEquals(3, bridge.fake.outbox.size)
    }

    @Test
    fun aMessageThatCannotBeSavedAgainIsNotLostWithItsHub() = runTest {
        val bridge = QueueBridge()
        val client = client(bridge, UnconfinedTestDispatcher(testScheduler), others = mapOf(studio to studioNode))
        bridge.fake.outbox += relayed("studio", studio)
        bridge.canSave = false
        client.removeHost(hub)
        assertEquals(listOf("outbox-studio"), bridge.fake.outbox.map { it.entryId })
    }

    @Test
    fun aMessageTheHubTriedKeepsItsIdAlsoAfterResend() = runTest {
        val bridge = QueueBridge()
        val client = client(bridge, UnconfinedTestDispatcher(testScheduler), others = mapOf(studio to studioNode))
        bridge.fake.outbox += relayed("studio", studio)
        connect(bridge, 1)
        val sending = launch { client.retryOutboxItem(HostScopedThreadId.format(studio, "thr-studio"), "outbox-studio") }
        runCurrent()
        assertEquals(1, bridge.fake.sentRpcs.count { it.method == "send_input" })
        sending.cancelAndJoin()
        // No answer came. The person picked Resend while the Hub was away, which clears the error.
        bridge.fake.outbox[0] = bridge.fake.outbox[0].copy(status = OutboxStatus.QUEUED, lastError = null)
        client.removeHost(hub)
        assertEquals("crq-studio", bridge.fake.outbox.single().clientRequestId)
    }

    /** Like the Rust outbox: one entry of a thread at a time, a failed one holds the rest, one on its way cannot be cancelled, and the id of one that was tried is not taken again. */
    private class QueueBridge(val fake: FakeNativeClientBridge = FakeNativeClientBridge()) : NativeClientBridge by fake {
        var takeError: Throwable? = null
        var canSave = true
        val attempted = HashSet<String>()

        override fun enqueueOutboxMessage(
            entryId: String, clientRequestId: String, environmentId: String, threadId: String, payloadJson: String, nowMs: Long, kind: NativeOutboxKind,
        ): Boolean = canSave && clientRequestId !in attempted && fake.enqueueOutboxMessage(entryId, clientRequestId, environmentId, threadId, payloadJson, nowMs, kind)

        override fun takeReadyOutboxEntries(environmentId: String, socketGeneration: Long, nowMs: Long, maxEntries: Int): List<NativeOutboxEntryRecord> {
            takeError?.let { throw it }
            val heads = fake.outbox.filter { it.environmentId == environmentId }.distinctBy { it.threadId }.filter { it.status == OutboxStatus.QUEUED }
            heads.forEach { head -> fake.outbox[fake.outbox.indexOf(head)] = head.copy(status = OutboxStatus.SENDING) }
            return heads.take(maxEntries)
        }

        override fun onOutboxSocketReconnected(environmentId: String, newSocketGeneration: Long, nowMs: Long): List<NativeOutboxEntryRecord> {
            fake.outbox.indices.forEach { if (fake.outbox[it].environmentId == environmentId && fake.outbox[it].status == OutboxStatus.SENDING) fake.outbox[it] = fake.outbox[it].copy(status = OutboxStatus.QUEUED) }
            return fake.onOutboxSocketReconnected(environmentId, newSocketGeneration, nowMs)
        }

        override fun cancelOutboxEntry(entryId: String, nowMs: Long): Boolean =
            fake.outbox.none { it.entryId == entryId && it.status == OutboxStatus.SENDING } && fake.cancelOutboxEntry(entryId, nowMs)
    }

    private fun client(bridge: QueueBridge, dispatcher: kotlinx.coroutines.CoroutineDispatcher, app: android.content.Context? = null, others: Map<String, String> = emptyMap()): LiveGoatCoreClient {
        val store = object : SecureSecretStore {
            private val data = HashMap<String, String>()
            override fun getString(key: String) = data[key]
            override fun putString(key: String, value: String): Boolean { data[key] = value; return true }
            override fun remove(key: String) = data.remove(key) != null
            override fun contains(key: String) = key in data
        }
        val machines = mapOf(hub to "pennode".padEnd(26, 'a')) + others
        CutoverPairedMachineStore(store).savePairedMachines(machines.map { (environmentId, nodeId) -> CutoverPairedMachineRecord(
            environmentId = environmentId, label = "Mac Studio", nodeId = nodeId, remoteNoisePubB64 = "a".repeat(43), deviceId = "dev-$environmentId",
            relays = listOf("wss://relay.example.com"), direct = emptyList(), routeKind = ConnectionRouteKind.PEN_RELAY, phoneKeyRef = null,
        ) })
        return LiveGoatCoreClient(penChannel = PenChannel.DEV, bridge = bridge, secretStore = store, ioDispatcher = dispatcher, applicationContext = app)
    }

    private fun connect(bridge: QueueBridge, epoch: Long) {
        val socket = bridge.fake.openedManagedSockets.last { it.first == hub }.second.socketId
        bridge.fake.emitChange(NativeClientChange(
            revision = epoch * 10, kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = hub, socketId = socket, attachmentEpoch = epoch, connected = true,
        ))
        bridge.fake.emitInboundFrame(hub, socket, """{"type":"phone_hello","environmentId":"$hub","label":"Mac Studio"}""")
    }

    private inner class InboxClient(base: PreviewGoatCoreClient = PreviewGoatCoreClient()) : GoatCoreClient by base, InboxQueueClient {
        val queue = MutableStateFlow(InboxQueueSnapshot(listOf(InboxQueueItem(
            id = "inbox-r1", kind = InboxQueueKind.APPROVAL, machineId = hub, machineLabel = "Mac", threadTitle = "child", title = "Run a command",
            environmentId = hub, requestId = "r1", threadId = "child", detail = "ls", approvalRequestKind = InboxApprovalRequestKind.COMMAND, canOperate = true,
        ))))
        override val workspace: StateFlow<WorkspaceSnapshot> = MutableStateFlow(
            base.workspace.value.copy(threads = listOf(summary("parent"), summary("child").copy(parentThreadId = "$hub::parent"))),
        )
        override val inboxQueue: StateFlow<InboxQueueSnapshot> = queue
        override suspend fun respondInboxApproval(ref: InboxRequestRef, decision: String): CoreActionResult = CoreActionResult.Accepted
        override suspend fun answerInboxQuestions(ref: InboxRequestRef, answers: Map<String, InboxQuestionAnswer>): CoreActionResult = CoreActionResult.Accepted
    }

    private fun summary(id: String): ThreadSummary = PreviewGoatCoreClient().workspace.value.threads.first().copy(
        id = "$hub::$id", environmentId = hub, title = id, parentThreadId = null, isPinned = false,
    )

    private fun workspace() = WorkspaceSnapshot(
        connectionState = CoreConnectionState.Connected(hub, "Mac Studio", "Pen Relay"), activeEnvironmentName = "Mac Studio", accountInitial = "G",
        needsYouCount = 0, bots = emptyList(), threads = emptyList(), inboxItems = emptyList(), librarySections = emptyList(), hosts = emptyList(),
    )

    private fun cardFrames(
        test: TestScope, ws: MutableStateFlow<WorkspaceSnapshot>,
        flows: ConcurrentHashMap<String, MutableStateFlow<ThreadDetailSnapshot?>> = ConcurrentHashMap(),
    ) = LiveGoatCoreClientFrames(
        workspaceFlow = ws, threadFlows = flows, streamingDeltaFlows = ConcurrentHashMap(), latestSeqByThread = ConcurrentHashMap(),
        defaultThreadSnapshot = { id -> ThreadDetailSnapshot(id, id, "Mac Studio", "Claude", false, emptyList()) }, isConnected = { true },
        clockMs = { 1_770_000_000_000L + test.testScheduler.currentTime }, coalesceScope = test.backgroundScope,
    )

    private fun TestScope.settle() { advanceTimeBy(2_500); runCurrent() }

    private fun card(id: String, title: String, vararg fields: Pair<String, String>, at: Int = 1): JSONObject = JSONObject()
        .put("id", id).put("title", title).put("status", "idle").put("updatedAt", "2026-12-21T12:00:0${at}Z").apply { fields.forEach { (k, v) -> put(k, v) } }

    private fun one(card: JSONObject): String = JSONObject().put("type", "card_changed").put("card", card).toString()
    private fun cards(cards: List<JSONObject>): String = JSONObject().put("type", "cards_changed").put("cards", JSONArray(cards)).toString()

    /** Bytes this thread allocates in [block]. The class is not part of Android's API, so it is looked up by name. */
    private fun allocated(block: () -> Unit): Long {
        val bean = Class.forName("java.lang.management.ManagementFactory").getMethod("getThreadMXBean").invoke(null)
        val read = Class.forName("com.sun.management.ThreadMXBean").getMethod("getThreadAllocatedBytes", java.lang.Long.TYPE)
        val id = Thread.currentThread().id
        val before = read.invoke(bean, id) as Long
        block()
        return read.invoke(bean, id) as Long - before
    }
}
