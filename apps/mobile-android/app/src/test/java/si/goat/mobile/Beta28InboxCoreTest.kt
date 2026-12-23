package si.goat.mobile

import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.async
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
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.Beta26Computer.Companion.AT
import si.goat.mobile.Beta26Computer.Companion.ENV
import si.goat.mobile.Beta26Computer.Companion.MINI
import si.goat.mobile.Beta26Computer.Companion.REMOTE
import si.goat.mobile.Beta26Computer.Companion.line
import si.goat.mobile.Beta26Computer.Companion.page
import si.goat.mobile.Beta26Computer.Companion.summary
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.ffi.InboxPhase
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.ThreadLogNotes
import si.goat.mobile.features.inbox.InboxQueueItem
import si.goat.mobile.features.inbox.InboxRequestRef
import si.goat.mobile.features.inbox.InboxSecretReply
import si.goat.mobile.features.threads.ServerQueueAndHoldStore
import si.goat.mobile.features.threads.detail.ThreadLogFactsStore
import si.goat.mobile.features.threads.detail.ThreadOpenStore
import si.goat.mobile.features.threads.list.ThreadHostAccessStore

/** The four rules of the shared Inbox core that the app has to keep itself (devlog 2026-12-23-core-inbox-requests). */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "en")
class Beta28InboxCoreTest {
    @Before
    fun setUp() {
        Dispatchers.setMain(UnconfinedTestDispatcher())
        reset()
    }

    @After
    fun tearDown() {
        reset()
        Dispatchers.resetMain()
    }

    private fun reset() {
        ThreadLogFactsStore.clearAllForTests()
        ServerQueueAndHoldStore.clearAllForTests()
        ThreadOpenStore.clearForTests()
        ThreadLogNotes.clearForTests()
        ThreadHostAccessStore.clearForTesting()
    }

    // ---- 1: only an answer that the request took is sent ----

    @Test
    fun aRequestIsAnsweredOnceHoweverManyScreensTry() = runTest {
        val pc = Beta26Computer.start(this)
        pc.inbox(approval("r1"))
        pc.hold("resolve_request")
        val first = async(start = CoroutineStart.UNDISPATCHED) { pc.client.respondInboxApproval(ref("r1"), "accept") }
        runCurrent()
        assertEquals(InboxPhase.SUBMITTING to true, pc.item().requestState to pc.item().responding)
        assertClosed(pc.client.respondInboxApproval(ref("r1"), "decline"))
        pc.release("resolve_request")
        assertEquals(CoreActionResult.Accepted, first.await())
        assertEquals("The list still shows it", InboxPhase.RESOLVED, pc.item().requestState)
        pc.inbox(approval("r1"))
        assertClosed(pc.client.respondInboxApproval(ref("r1"), "accept"))
        assertEquals(listOf("accept"), pc.sent("resolve_request").map { it.getString("outcome") })
    }

    @Test
    fun anAnswerToARequestThatIsNotOnScreenGoesNowhere() = runTest {
        val pc = Beta26Computer.start(this)
        pc.pages["thr-r"] = page("thr-r", open(5, "ask-1", "resend", "Send failed"), open(6, "ask-2", "resend", "Again"))
        pc.inbox(summary("resend", "Send failed"))
        pc.client.openInboxRequest(pc.item().id)
        pc.pump()
        assertEquals("ask-1", pc.item().requestId)
        val other = InboxRequestRef(pc.item().id, REMOTE, REMOTE, "thr-r", "ask-2")
        assertClosed(pc.client.answerInboxDecision(other, "resend"))
        assertTrue(pc.sent("resolve_request").isEmpty())
    }

    @Test
    fun onlyTheSameAnswerGoesAgainWithTheKeyOfOneThatMayHaveArrived() = runTest {
        val pc = Beta26Computer.start(this)
        pc.inbox(approval("r1"))
        fun keys() = pc.bridge.sentRpcs.filter { it.method == "resolve_request" }.map { it.clientRequestId }
        suspend fun unanswered(decision: String) {
            pc.hold("resolve_request")
            val sent = async(start = CoroutineStart.UNDISPATCHED) { pc.client.respondInboxApproval(ref("r1"), decision) }
            advanceTimeBy(16_000)
            runCurrent()
            assertTrue("${sent.await()}", sent.await() != CoreActionResult.Accepted)
        }
        unanswered("accept")
        unanswered("accept")
        unanswered("decline")
        assertEquals(3, keys().size)
        assertEquals("The same answer", keys()[0], keys()[1])
        assertTrue("Another answer", keys()[2] != keys()[0])
    }

    @Test
    fun anAnswerSavedWhileTheComputerWasAwayCanBeRefusedLater() = runTest {
        val pc = Beta26Computer.start(this)
        pc.inbox(approval("r1"))
        val socket = pc.bridge.openedManagedSockets.last { it.first == ENV }.second.socketId
        pc.bridge.emitChange(
            NativeClientChange(revision = 50L, kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = ENV, socketId = socket, attachmentEpoch = 1L, connected = false),
        )
        runCurrent()
        val saved = pc.client.respondInboxApproval(ref("r1"), "accept")
        assertTrue("$saved", saved is CoreActionResult.QueuedOffline)
        assertClosed(pc.client.respondInboxApproval(ref("r1"), "decline"))
        assertEquals(1, pc.bridge.outbox.size)
        val params = JSONObject(pc.bridge.outbox.single().payloadJson).getJSONObject("params")
        assertEquals("thr-o" to "r1", params.getString("threadId") to params.getString("requestId"))
        // The computer decides against it when it is back, so the person can answer again.
        pc.hold("resolve_request")
        pc.await("a new connection") { pc.bridge.openedManagedSockets.last { it.first == ENV }.second.socketId != socket }
        pc.connect(ENV, epoch = 2L)
        pc.hello()
        pc.inbox(approval("r1"))
        assertEquals("The older list still shows it", InboxPhase.RESOLVED, pc.item().requestState)
        pc.refuse("resolve_request")
        pc.release("resolve_request")
        pc.await("the refusal") { pc.item().requestState == InboxPhase.READY }
    }

    // ---- 2: a notification says which thread it is about ----

    @Test
    fun theThreadOfANotificationDecidesBetweenTwoComputersWithOneRequestId() = runTest {
        val pc = Beta26Computer.start(this, pairsMacmini = true)
        pc.connectMacmini(scopes = listOf("orchestration:read", "orchestration:operate"))
        pc.inbox(approval("r1", "thr-a"))
        pc.inbox(approval("r1", "thr-b"), env = MINI)
        assertEquals(2, pc.items().size)
        assertClosed(pc.client.respondInboxApproval(InboxRequestRef("r1", "", "", "", "r1"), "accept"))
        val answer = async(start = CoroutineStart.UNDISPATCHED) { pc.client.respondInboxApproval(InboxRequestRef("r1", MINI, MINI, "thr-b", "r1"), "accept") }
        pc.pump()
        assertEquals(CoreActionResult.Accepted, answer.await())
        val sent = pc.bridge.sentRpcs.single { it.method == "resolve_request" }
        assertEquals(MINI to "thr-b", sent.environmentId to JSONObject(sent.paramsJson).getString("threadId"))
    }

    @Test
    fun aNotificationAboutAnUnnamedSummaryGoesToTheComputerThatAsks() = runTest {
        val pc = Beta26Computer.start(this)
        pc.inbox(summary("approval", "Run a command"))
        val answer = async(start = CoroutineStart.UNDISPATCHED) { pc.client.respondInboxApproval(InboxRequestRef("r9", REMOTE, REMOTE, "thr-r", "r9"), "decline") }
        pc.pump()
        assertEquals(CoreActionResult.Accepted, answer.await())
        val sent = pc.sent("resolve_request").single()
        assertEquals(listOf("thr-r", "r9", REMOTE), listOf(sent.getString("threadId"), sent.getString("requestId"), sent.getJSONObject("machine").getString("nodeId")))
    }

    @Test
    fun aNotificationAboutAShortenedRequestReadsTheThreadFirst() = runTest {
        val pc = Beta26Computer.start(this)
        pc.pages["thr-r"] = page("thr-r", open(5, "req-1", "approval", "Run a command").put("context", "rm -r build"))
        pc.inbox(summary("approval", "Run a command").put("dock", JSONObject().put("threadId", "thr-r").put("requestId", "req-1")))
        val answer = async(start = CoroutineStart.UNDISPATCHED) { pc.client.respondInboxApproval(InboxRequestRef("req-1", REMOTE, REMOTE, "thr-r", "req-1"), "decline") }
        pc.pump()
        assertEquals(CoreActionResult.Accepted, answer.await())
        val order = pc.bridge.sentRpcs.map { it.method }.filter { it == "read_page" || it == "resolve_request" }
        assertEquals(listOf("read_page", "resolve_request"), order)
        val sent = pc.sent("resolve_request").single()
        assertEquals(listOf("thr-r", "req-1", REMOTE), listOf(sent.getString("threadId"), sent.getString("requestId"), sent.getJSONObject("machine").getString("nodeId")))
    }

    @Test
    fun aNotificationCanBeFasterThanTheListOfItsComputer() = runTest {
        val pc = Beta26Computer.start(this)
        val early = async(start = CoroutineStart.UNDISPATCHED) { pc.client.respondInboxApproval(ref("r1"), "accept") }
        pc.pump()
        assertEquals(CoreActionResult.Accepted, early.await())
        assertEquals("r1", pc.sent("resolve_request").single().getString("requestId"))
        pc.inbox()
        assertClosed(pc.client.respondInboxApproval(ref("r2"), "accept"))
    }

    @Test
    fun aPairedComputerThatOnlyItsHubReachesIsAnsweredOverTheHub() = runTest {
        val pc = Beta26Computer.start(this, pairsMacmini = true)
        pc.emit(
            JSONObject().put("type", "card_changed").put("subId", "sub-cards").put(
                "card",
                JSONObject().put("id", "thr-r").put("kind", "user").put("title", "Release").put("status", "idle").put("updatedAt", AT)
                    .put("machine", JSONObject().put("nodeId", REMOTE).put("name", "macmini")),
            ),
        )
        assertTrue("The hub relays it", pc.client.runtime.isConnected(MINI) && !pc.client.runtime.isDirectlyConnected(MINI))
        pc.inbox(approval("r1", "thr-r").put("machine", JSONObject().put("nodeId", REMOTE).put("name", "macmini")))
        assertTrue("The hub's permission counts", pc.item().canOperate)
        val answer = async(start = CoroutineStart.UNDISPATCHED) { pc.client.respondInboxApproval(requireNotNull(pc.item().requestRef()), "accept") }
        pc.pump()
        assertEquals(CoreActionResult.Accepted, answer.await())
        val sent = pc.bridge.sentRpcs.single { it.method == "resolve_request" }
        assertEquals(ENV to REMOTE, sent.environmentId to JSONObject(sent.paramsJson).getJSONObject("machine").getString("nodeId"))
    }

    @Test
    fun theNextRequestIsReadAgainAfterItsCardClosedWhileLoading() = runTest {
        val pc = Beta26Computer.start(this)
        pc.pages["thr-r"] = page("thr-r", open(5, "ask-1", "resend", "Send failed"))
        pc.inbox(summary("resend", "Send failed"))
        val id = pc.item().id
        pc.client.openInboxRequest(id)
        pc.pump()
        val answer = async(start = CoroutineStart.UNDISPATCHED) { pc.client.answerInboxDecision(requireNotNull(pc.item().requestRef()), "resend") }
        pc.pump()
        assertEquals(CoreActionResult.Accepted, answer.await())
        pc.client.closeInboxRequest(id)
        // The hub uses the same item for the thread's next request.
        pc.inbox(summary("resend", "Again").put("createdAt", "2026-12-23T09:00:00Z"))
        // As after a break in the connection, the phone has to read the thread again.
        ThreadLogNotes.clearForTests()
        ThreadOpenStore.showsSaved(HostScopedThreadId(REMOTE, "thr-r").compositeId, 1L)
        pc.pages["thr-r"] = page("thr-r", line(6, "request.resolved") { put("requestId", "ask-1") }, open(7, "ask-2", "resend", "Again"))
        pc.hold("read_page")
        pc.client.openInboxRequest(id)
        assertEquals(InboxPhase.LOADING, pc.item().requestState)
        pc.client.closeInboxRequest(id)
        pc.client.openInboxRequest(id)
        pc.release("read_page")
        assertEquals("ask-2" to InboxPhase.READY, pc.item().requestId to pc.item().requestState)
    }

    @Test
    fun anAnswerByItemAloneNeverPicksTheRequestOfASummary() = runTest {
        val pc = Beta26Computer.start(this)
        pc.pages["thr-r"] = page("thr-r", open(5, "ask-1", "resend", "Send failed"))
        pc.inbox(summary("resend", "Send failed"))
        val answer = async(start = CoroutineStart.UNDISPATCHED) { pc.client.respondToInboxItem(pc.item().id, false) }
        pc.pump()
        assertTrue("${answer.await()}", answer.await() is CoreActionResult.Rejected)
        assertTrue(pc.sent("resolve_request").isEmpty())
        assertTrue("Nobody saw it, so nothing is read for it", pc.sent("read_page").isEmpty())
    }

    @Test
    fun aListFromBeforeAReconnectDoesNotRefuseANotification() = runTest {
        val pc = Beta26Computer.start(this)
        pc.inbox()
        val socket = pc.bridge.openedManagedSockets.last { it.first == ENV }.second.socketId
        pc.bridge.emitChange(
            NativeClientChange(revision = 50L, kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = ENV, socketId = socket, attachmentEpoch = 1L, connected = false),
        )
        pc.await("a new connection") { pc.bridge.openedManagedSockets.last { it.first == ENV }.second.socketId != socket }
        pc.connect(ENV, epoch = 2L)
        pc.hello()
        val answer = async(start = CoroutineStart.UNDISPATCHED) { pc.client.respondInboxApproval(ref("r-new"), "accept") }
        pc.pump()
        assertEquals(CoreActionResult.Accepted, answer.await())
    }

    // ---- 3: a listed secret is read from its thread ----

    @Test
    fun aListedSecretIsReadBeforeItIsAnswered() = runTest {
        val pc = Beta26Computer.start(this)
        val asked = open(5, "sec-1", "secret", "npm token").put("secret", JSONObject().put("kind", "login").put("label", "npm token").put("reason", "To publish"))
        pc.pages["thr-o"] = page("thr-o", asked)
        pc.inbox(own("secret", "sec-1"))
        assertEquals("Also on the computer that asks", InboxPhase.NEEDS_LOADING, pc.item().requestState)
        val answer = async(start = CoroutineStart.UNDISPATCHED) { pc.client.answerInboxSecret(ref("sec-1"), InboxSecretReply.Login("ada", "pw", "")) }
        pc.pump()
        assertEquals(CoreActionResult.Accepted, answer.await())
        assertEquals(1, pc.sent("read_page").size)
        val sent = pc.sent("answer_secret_request").single()
        assertEquals("sec-1" to "save_login", sent.getString("requestId") to sent.getJSONObject("answer").getString("type"))
    }

    @Test
    fun aSecretWhoseThreadCannotBeReadIsNotAnswered() = runTest {
        val pc = Beta26Computer.start(this)
        pc.inbox(own("secret", "sec-1"))
        pc.refuse("read_page")
        val answer = async(start = CoroutineStart.UNDISPATCHED) { pc.client.answerInboxSecret(ref("sec-1"), InboxSecretReply.Save("value")) }
        pc.pump()
        advanceTimeBy(20_000)
        pc.pump()
        assertTrue("${answer.await()}", answer.await() is CoreActionResult.Rejected)
        assertTrue(pc.sent("answer_secret_request").isEmpty())
    }

    // ---- 4: an approval is never allowed for good ----

    @Test
    fun anApprovalNeverOffersToAllowForGood() = runTest {
        val pc = Beta26Computer.start(this)
        pc.inbox(approval("r1", options = listOf("accept", "acceptAlways", "decline")))
        assertEquals(listOf("accept", "decline"), pc.item().approvalOptions?.map { it.decision })
        assertTrue(pc.client.respondInboxApproval(ref("r1"), "acceptAlways") is CoreActionResult.Rejected)
        assertTrue(pc.sent("resolve_request").isEmpty())
        assertEquals("It can still be answered", InboxPhase.READY, pc.item().requestState)
    }

    // ---- Helpers ----

    private fun Beta26Computer.items(): List<InboxQueueItem> = client.inboxQueue.value.items
    private fun Beta26Computer.item(): InboxQueueItem = items().single()
    private fun ref(requestId: String) = InboxRequestRef("pending:thr-o:$requestId", ENV, ENV, "thr-o", requestId)
    private fun assertClosed(result: CoreActionResult) = assertEquals("$result", "request_not_found", (result as? CoreActionResult.Rejected)?.reason)

    private fun own(kind: String, requestId: String, threadId: String = "thr-o") = JSONObject()
        .put("id", "pending:$threadId:$requestId").put("kind", kind).put("source", "pending_request").put("title", "Title").put("context", "Context")
        .put("from", JSONObject().put("threadId", threadId)).put("status", "open").put("createdAt", AT).put("updatedAt", AT)
        .put("pending", JSONObject().put("threadId", threadId).put("requestId", requestId))

    private fun approval(requestId: String, threadId: String = "thr-o", options: List<String> = listOf("accept", "decline")) = own("approval", requestId, threadId).apply {
        getJSONObject("pending").put(
            "approval", JSONObject().put("kind", "command").put("prompt", "ls").put("options", JSONArray(options.map { JSONObject().put("decision", it).put("label", it) })),
        )
    }

    private fun open(seq: Long, id: String, kind: String, summary: String) = line(seq, "request.opened") { put("requestId", id).put("kind", kind).put("summary", summary) }
}
