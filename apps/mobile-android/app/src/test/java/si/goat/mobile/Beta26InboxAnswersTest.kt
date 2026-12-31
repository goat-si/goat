package si.goat.mobile

import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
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
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.Beta26Computer.Companion.AT
import si.goat.mobile.Beta26Computer.Companion.ENV
import si.goat.mobile.Beta26Computer.Companion.REMOTE
import si.goat.mobile.Beta26Computer.Companion.line
import si.goat.mobile.Beta26Computer.Companion.page
import si.goat.mobile.Beta26Computer.Companion.summary
import si.goat.mobile.core.ffi.DirectInboxUniFfi
import si.goat.mobile.core.ffi.InboxPhase
import si.goat.mobile.core.rpc.ThreadLogNotes
import si.goat.mobile.features.inbox.InboxDisplayMode
import si.goat.mobile.features.inbox.InboxHandoffAction
import si.goat.mobile.features.inbox.InboxQueueItem
import si.goat.mobile.features.inbox.InboxQueueKind
import si.goat.mobile.features.inbox.InboxQueueViewModel
import si.goat.mobile.features.inbox.InboxRequestBody
import si.goat.mobile.features.inbox.InboxResponseCapability
import si.goat.mobile.features.inbox.InboxSecretKind
import si.goat.mobile.features.inbox.InboxSecretReply
import si.goat.mobile.features.inbox.InboxUndoClock
import si.goat.mobile.features.inbox.acceptsSecret
import si.goat.mobile.features.inbox.allowsHandoff
import si.goat.mobile.features.threads.ServerQueueAndHoldStore
import si.goat.mobile.features.threads.detail.ThreadLogFactsStore
import si.goat.mobile.features.threads.detail.ThreadOpenStore
import si.goat.mobile.features.threads.list.ThreadHostAccessStore

/**
 * Beta .26, answers from any device (AUDIT_CROSS_DEVICE_ANSWERS A1 to A5). The phone is paired to one computer, and that one relays the
 * request of another as a summary without an id. The real client reads the thread and answers there.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "en")
class Beta26InboxAnswersTest {
    private var openUi: Beta26Ui? = null

    @Before
    fun setUp() {
        Dispatchers.setMain(UnconfinedTestDispatcher())
        reset()
    }

    @After
    fun tearDown() {
        openUi?.close()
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

    // ---- A1: the phone's own permission ----

    @Test
    fun a1_aPhoneWithoutTheOperatePermissionCannotAnswer() = runTest {
        val pc = Beta26Computer.start(this, scopes = listOf("orchestration:read"))
        pc.inbox(own("approval", "r1"), summary("resend", "Resend?"))
        assertEquals(listOf(false, false), pc.items().map { it.canOperate })
    }

    @Test
    fun a1_aPhoneThatMayOperateCanAnswer() = runTest {
        val pc = Beta26Computer.start(this)
        pc.inbox(own("approval", "r1"), summary("resend", "Resend?"))
        assertEquals(listOf(true, true), pc.items().map { it.canOperate })
        pc.hello(scopes = listOf("orchestration:read"))
        assertEquals("The permission was taken away", listOf(false, false), pc.items().map { it.canOperate })
    }

    @Test
    fun a1_theComputerThatTakesTheAnswerDecides() = runTest {
        val pc = Beta26Computer.start(this, pairsMacmini = true)
        pc.inbox(summary("resend", "Send failed"))
        assertEquals("Over the hub", listOf(true), pc.items().map { it.canOperate })
        pc.connectMacmini(scopes = listOf("orchestration:read"))
        assertEquals("Straight to the computer, which allows only reading", listOf(false), pc.items().map { it.canOperate })
    }

    @Test
    fun a2_aComputerThatIsPairedTooShowsItsRequestOnce() = runTest {
        val pc = Beta26Computer.start(this, pairsMacmini = true)
        pc.inbox(summary("approval", "Run a command"), summary("question", "Which region?"))
        pc.connectMacmini(scopes = listOf("orchestration:read", "orchestration:operate"))
        assertEquals(2, pc.items().size)
        pc.inbox(own("approval", "req-1", "thr-r"), env = Beta26Computer.MINI)
        assertEquals("The computer that asks speaks for its own thread", listOf("req-1"), pc.items().map { it.requestId })
    }

    // ---- A2: the thread is read without looking at it ----

    @Test
    fun a2_anOpenCardReadsItsThreadOverTheHubAndIsNotAVisit() = runTest {
        val pc = relayed("resend", "Send failed", resend("resend:run-1", "Send failed"))
        assertEquals(InboxPhase.NEEDS_LOADING, pc.item().requestState)
        assertTrue("Nothing is read for a closed card", pc.sent("read_page").isEmpty())
        pc.hold("read_page")
        pc.client.openInboxRequest(pc.item().id)
        pc.pump()
        assertEquals(InboxPhase.LOADING, pc.item().requestState)
        val asked = pc.sent("read_page").single()
        assertEquals("thr-r" to REMOTE, asked.getString("threadId") to asked.getJSONObject("machine").getString("nodeId"))
        pc.release("read_page")
        assertEquals(InboxPhase.READY, pc.item().requestState)
        val rt = pc.client.runtime
        assertTrue("The person did not open the thread", rt.activeThreadIdsByEnv.isEmpty())
        assertTrue(rt.screenThreads.isEmpty())
        val presence = pc.bridge.sentRawTextFrames.map { it.second }.filter { "set_client_presence" in it }
        assertTrue("No computer hears of a visit: ${presence}", presence.none { "thr-r" in it })
    }

    @Test
    fun a2_aClosedCardForgetsWhatItRead() = runTest {
        val pc = opened("resend", "Send failed", resend("resend:run-1", "Send failed"))
        assertEquals(InboxResponseCapability.LIVE, pc.item().responseCapability)
        pc.client.closeInboxRequest(pc.item().id)
        runCurrent()
        assertEquals(InboxPhase.NEEDS_LOADING, pc.item().requestState)
        assertNull(pc.item().requestRef())
    }

    // ---- A3: the real request, for every kind ----

    @Test
    fun a3_aRelayedResendIsAnsweredOnItsComputer() = runTest {
        val pc = opened("resend", "Send failed", resend("resend:run-1", "Send failed"))
        val item = pc.item()
        assertEquals("resend:run-1", item.requestId)
        assertEquals(listOf("resend", "dropped"), item.decisionOptions.map { it.id })
        assertTrue("The reason shows", item.detail.orEmpty().contains("Send failed"))
        val vm = viewModel(pc)
        vm.answerDecision(item, "resend")
        assertAnswered(pc, "resend:run-1") { assertEquals("resend", getString("outcome")) }
    }

    @Test
    fun a3_aRelayedApprovalShowsItsCommandBeforeItCanBeAllowed() = runTest {
        val pc = opened("approval", "Run a command", approval("req-1", "Run a command", "rm -r build"))
        val item = pc.item()
        assertEquals("req-1", item.requestId)
        assertTrue("$item", "rm -r build" in "${item.detail} ${item.approvalReason}")
        assertEquals(listOf("accept", "decline"), item.approvalOptions?.map { it.decision })
        val vm = viewModel(pc)
        assertTrue(vm.approve(item, "accept", grouped = false))
        assertAnswered(pc, "req-1") { assertEquals("accept", getString("outcome")) }
    }

    @Test
    fun a3_aRelayedQuestionTakesItsRealQuestions() = runTest {
        val pc = opened("question", "Which region?", question("ask-1", "Which region?"))
        val item = pc.item()
        assertEquals(listOf("region"), item.questions.map { it.id })
        assertEquals(listOf("EU", "US"), item.questions.single().options.map { it.label })
        val vm = viewModel(pc)
        vm.select(item, item.questions.single(), "eu")
        vm.submit(item)
        assertAnswered(pc, "ask-1") { assertEquals("eu", getJSONObject("answers").getString("region")) }
    }

    @Test
    fun a3_aRelayedDecisionShowsWhatEachChoiceMeans() = runTest {
        val pc = opened("decision", "Ship it?", decision("dec-1", "Ship it?"))
        val item = pc.item()
        assertEquals(listOf("Goes live", "Stays in beta"), item.decisionOptions.map { it.consequence })
        assertEquals("ship", item.decisionRecommended)
        assertTrue("The context shows", item.detail.orEmpty().contains("All checks are green"))
        val vm = viewModel(pc)
        vm.answerDecision(item, "wait")
        assertAnswered(pc, "dec-1") { assertEquals("decided" to "wait", getString("outcome") to getString("optionId")) }
    }

    @Test
    fun a3_aRelayedHandoffAndSecretAreTakenOverOnTheirComputer() = runTest {
        val handoff = line(5, "request.opened") {
            put("requestId", "hand-1").put("kind", "handoff").put("summary", "Solve the captcha")
                .put("handoff", JSONObject().put("target", JSONObject().put("kind", "browser").put("tabId", "t1")).put("need", "captcha").put("title", "Solve the captcha").put("location", "Browser tab"))
        }
        // The computer's own list names the request without what to do and where.
        val here = Beta26Computer.start(this).apply { pages["thr-o"] = page("thr-o", handoff); inbox(own("handoff", "hand-1")); open() }
        assertEquals("captcha" to "t1", here.item().handoffNeed to here.item().handoffTabId)
        reset()
        val pc = opened("handoff", "Solve the captcha", handoff)
        assertEquals("hand-1", pc.item().requestId)
        assertEquals(listOf("Browser tab", "captcha", "t1"), listOf(pc.item().handoffLocation, pc.item().handoffNeed, pc.item().handoffTabId))
        val vm = viewModel(pc)
        vm.handoff(pc.item(), InboxHandoffAction.OPENED)
        pc.pump()
        val taken = pc.sent("handoff_take_over").single()
        assertEquals(listOf("thr-r", "hand-1", REMOTE), listOf(taken.getString("threadId"), taken.getString("requestId"), taken.getJSONObject("machine").getString("nodeId")))

        val secret = line(6, "request.opened") {
            put("requestId", "sec-1").put("kind", "secret").put("summary", "npm token")
                .put("secret", JSONObject().put("kind", "login").put("label", "npm token").put("reason", "To publish"))
        }
        pc.pages["thr-s"] = page("thr-s", secret)
        pc.inbox(summary("secret", "npm token", "thr-s"))
        pc.open()
        assertEquals("sec-1" to InboxSecretKind.LOGIN, pc.item().requestId to pc.item().secretKind)
        vm.secret(pc.item(), InboxSecretReply.Login("ada", "pw", ""))
        pc.pump()
        assertEquals("sec-1", pc.sent("answer_secret_request").single().getString("requestId"))
    }

    @Test
    fun a3_theSameSummaryWinsOverTheNewestAndTheNewestIsTheLastResort() = runTest {
        val both = arrayOf(question("ask-old", "Which region?", seq = 5), question("ask-new", "Which name?", seq = 6))
        assertEquals("ask-old", opened("question", "Which region?", *both).item().requestId)
        reset()
        assertEquals("ask-new", opened("question", "Something else", *both).item().requestId)
        reset()
        val cut = "Which region should the first of our new services run in, given that…"
        val long = question("ask-long", "Which region should the first of our new services run in, given that prices differ?", seq = 5)
        assertEquals("A summary that was cut", "ask-long", opened("question", cut, long, question("ask-new", "Which name?", seq = 6)).item().requestId)
    }

    @Test
    fun a3_aNamedRequestNeverTurnsIntoAnother() = runTest {
        val pc = Beta26Computer.start(this)
        pc.pages["thr-o"] = page("thr-o", question("ask-1", "Which region?", seq = 5), question("ask-2", "Which name?", seq = 6))
        // The computer's own item, cut because the thread's title is long.
        pc.inbox(own("question", "ask-1", "thr-o").put("truncated", true))
        assertEquals(InboxResponseCapability.OTHER, pc.item().responseCapability)
        pc.open()
        assertEquals("ask-1", pc.item().requestId)
        assertEquals(InboxResponseCapability.LIVE, pc.item().responseCapability)
        assertEquals("Which region?", pc.item().questions.single().text)
        pc.lines("thr-o", line(7, "request.resolved") { put("requestId", "ask-1").put("outcome", "answered") })
        assertFalse("The other question is not this card's", pc.item().requestId == "ask-2" && pc.item().responseCapability == InboxResponseCapability.LIVE)
    }

    @Test
    fun a3_theQuestionOfAnAgentIsFoundInTheCheckpoint() = runTest {
        val open = JSONObject().put("requestId", "agent-1").put("kind", "question").put("runId", "run-1").put("origin", "agent")
            .put("summary", "Which region?").put("context", "The new service needs a home.")
        val pc = opened("question", "Which region?", line(40, "checkpoint") { put("fold", JSONObject().put("openRequests", JSONArray().put(open))) })
        val item = pc.item()
        assertEquals("agent-1" to InboxPhase.READY, item.requestId to item.requestState)
        assertTrue("The question can be read", "Which region?" in item.questions.single().text)
        assertTrue(item.detail.orEmpty().contains("needs a home"))
    }

    @Test
    fun a3_anApprovalWithoutItsCommandStaysClosed() = runTest {
        val open = JSONObject().put("requestId", "req-9").put("itemId", "item-9").put("kind", "approval").put("runId", "run-1").put("summary", "Run a command")
        val checkpoint = line(40, "checkpoint") { put("fold", JSONObject().put("openRequests", JSONArray().put(open))) }
        val pc = opened("approval", "Run a command", checkpoint)
        assertFalse("The command is not known", pc.item().responseCapability == InboxResponseCapability.LIVE)
        assertEquals(InboxPhase.UNREACHABLE, pc.item().requestState)
        pc.lines(
            "thr-r",
            line(41, "item.completed") {
                put("runId", "run-1").put(
                    "item",
                    JSONObject().put("id", "item-9").put("type", "approval_request").put("requestId", "req-9").put("requestKind", "command").put("prompt", "rm -r build"),
                )
            },
            machine = REMOTE,
        )
        assertEquals("Now it can be read", InboxResponseCapability.LIVE, pc.item().responseCapability)
        assertEquals("req-9", pc.item().requestId)
        assertTrue("rm -r build" in "${pc.item().detail} ${pc.item().approvalReason}")
    }

    /** The computer names an item for a sign-in that it never writes. */
    @Test
    fun a3_aSignInDoesNotWaitForItsItem() = runTest {
        val pc = opened(
            "signin", "Claude needs a sign-in",
            line(5, "request.opened") { put("requestId", "sig-1").put("itemId", "signin:sig-1").put("kind", "signin").put("runId", "run-1").put("summary", "Claude needs a sign-in") },
        )
        assertEquals("sig-1" to InboxResponseCapability.LIVE, pc.item().requestId to pc.item().responseCapability)
        assertTrue("${pc.item().handoffActions}", InboxHandoffAction.COMPLETED in pc.item().handoffActions)
        assertFalse(pc.item().isTextCut)
    }

    /** The computer can use an id again. The list of a checkpoint then stands for the newer request. */
    @Test
    fun a3_theOpenListReplacesAnOlderRequestWithTheSameId() {
        fun asked(run: String, text: String, seq: Long) = line(seq, "request.opened") { put("requestId", "req-1").put("kind", "approval").put("runId", run).put("itemId", "item-1").put("summary", text) }
        fun known() = DirectInboxUniFfi.openRequests(ThreadLogNotes.openRequestLines("thr-r")).single().texts.first()
        ThreadLogNotes.record("thr-r", listOf(asked("run-1", "Push", 2)))
        assertEquals("Push", known())
        ThreadLogNotes.recordFold("thr-r", JSONObject().put("openRequests", JSONArray().put(asked("run-2", "List the files", 7))), 9)
        assertEquals("List the files", known())
        ThreadLogNotes.record("thr-r", listOf(asked("run-1", "Push", 2)))
        assertEquals("an older page changes nothing", "List the files", known())
    }

    @Test
    fun a3_anApprovalWithAContextAndNoItemCannotBeAllowed() = runTest {
        val pc = opened(
            "approval", "Run a command",
            line(5, "request.opened") {
                put("requestId", "req-9").put("itemId", "item-9").put("kind", "approval").put("runId", "run-1").put("summary", "Run a command").put("context", "The build folder is stale.")
            },
        )
        fun canAllow() = pc.item().approvalOptions.orEmpty().any { it.decision == "accept" }
        assertEquals("req-9" to true, pc.item().requestId to pc.item().isTextCut)
        assertFalse("The command is not known", canAllow())
        pc.lines(
            "thr-r",
            line(6, "item.completed") {
                put("runId", "run-1").put(
                    "item",
                    JSONObject().put("id", "item-9").put("type", "approval_request").put("requestId", "codex:9").put("requestKind", "command").put("prompt", "rm -r build"),
                )
            },
            machine = REMOTE,
        )
        assertTrue("rm -r build" in "${pc.item().detail} ${pc.item().approvalReason}")
        assertTrue("Now it can be read", canAllow() && !pc.item().isTextCut)
    }

    /** Also when the thread was read: the summary and the explanation are whole, and the command is not. */
    @Test
    fun a3_aCommandWithoutItsMiddleCannotBeAllowed() = runTest {
        val pc = opened("approval", "Run a command", approval("req-1", "Run a command", "tar cf a\n… [70000 bytes left out] …\nrm -r build").put("context", "The build folder is stale."))
        assertEquals("req-1" to true, pc.item().requestId to pc.item().isTextCut)
        assertEquals(listOf("decline"), pc.item().approvalOptions?.map { it.decision })
    }

    @Test
    fun a3_afterAnAnswerTheNextRequestDoesNotSlideUnderTheFinger() = runTest {
        val pc = opened("approval", "Run a command", approval("req-1", "Run a command", "ls", seq = 5), approval("req-2", "Run a command", "rm -r build", seq = 6))
        assertEquals("req-2", pc.item().requestId)
        pc.lines("thr-r", line(7, "request.resolved") { put("requestId", "req-2").put("outcome", "accept") }, machine = REMOTE)
        assertFalse(pc.item().responseCapability == InboxResponseCapability.LIVE)
        advanceTimeBy(10_000)
        runCurrent()
        assertEquals("The older one waits for its turn", "req-1", pc.item().requestId)
    }

    @Test
    fun a3_aNewerRequestOfTheSameKindLendsTheOpenCardNothing() = runTest {
        fun secret(id: String, label: String, seq: Long) = line(seq, "request.opened") {
            put("requestId", id).put("kind", "secret").put("summary", label)
                .put("secret", JSONObject().put("kind", "secret").put("label", label).put("reason", "For ${label}"))
        }
        val pc = opened("secret", "Stripe key", secret("sec-a", "Stripe key", 5))
        // The computer names a card by thread and kind, so the summary of the newer request arrives for the same card.
        pc.lines("thr-r", secret("sec-b", "OpenAI key", 6), machine = REMOTE)
        pc.inbox(summary("secret", "OpenAI key"))
        pc.pump()
        val item = pc.item()
        assertEquals(listOf("Stripe key", "For Stripe key", "sec-a"), listOf(item.title, item.detail, item.requestId))
        reset()
        val decided = opened("decision", "Something else", decision("dec-1", "Ship it?"))
        assertEquals("The last resort shows the question it answers", "Ship it?" to "dec-1", decided.item().title to decided.item().requestId)
    }

    @Test
    fun a3_aHandoffTakenOverDoesNotCountForTheNextOne() = runTest {
        fun handoff(id: String, phone: String, seq: Long) = line(seq, "request.opened") {
            put("requestId", id).put("kind", "handoff").put("summary", "Unlock ${phone}")
                .put("handoff", JSONObject().put("target", JSONObject().put("kind", "device")).put("title", "Unlock ${phone}").put("location", phone))
        }
        val pc = opened("handoff", "Unlock Phone 1", handoff("hand-a", "Phone 1", 5))
        val vm = viewModel(pc)
        vm.handoff(pc.item(), InboxHandoffAction.OPENED)
        pc.pump()
        assertTrue(pc.item().handoffOpened)
        assertEquals("The request says where, the answer does not", "Phone 1", pc.item().handoffHuman?.location)
        pc.client.closeInboxRequest(pc.item().id)
        pc.lines("thr-r", handoff("hand-b", "Phone 2", 6), machine = REMOTE)
        pc.inbox(summary("handoff", "Unlock Phone 2"))
        pc.pages["thr-r"] = page("thr-r", handoff("hand-a", "Phone 1", 5), handoff("hand-b", "Phone 2", 6))
        pc.open()
        val next = pc.item()
        assertEquals(listOf("hand-b", "Unlock Phone 2", "Phone 2"), listOf(next.requestId, next.title, next.handoffLocation))
        assertFalse("Nobody has looked at it yet", next.handoffOpened || next.handoffHuman != null || vm.actions.value.openedHandoff(next) != null)
        vm.handoff(next, InboxHandoffAction.COMPLETED)
        pc.pump()
        assertTrue("Nothing is reported as done", pc.sent("resolve_request").isEmpty())
        vm.handoff(next, InboxHandoffAction.OPENED)
        pc.pump()
        vm.handoff(pc.item(), InboxHandoffAction.COMPLETED)
        pc.pump()
        assertEquals("hand-b", pc.sent("resolve_request").single().getString("requestId"))
    }

    @Test
    fun a3_aRequestThatComesBackIsNotGivenUp() = runTest {
        val pc = opened("approval", "Run a command", approval("req-1", "Run a command", "ls", seq = 5))
        pc.lines("thr-r", line(6, "request.resolved") { put("requestId", "req-1").put("outcome", "accept") }, machine = REMOTE)
        assertFalse(pc.item().responseCapability == InboxResponseCapability.LIVE)
        advanceTimeBy(2_000)
        pc.lines("thr-r", approval("req-1", "Run a command", "ls", seq = 7), approval("req-2", "Run a command", "rm -r build", seq = 8), machine = REMOTE)
        advanceTimeBy(10_000)
        runCurrent()
        assertEquals("req-1", pc.item().requestId)
    }

    @Test
    fun a3_aLogThatStartsAgainIsReadFromItsStart() = runTest {
        val open = JSONObject().put("requestId", "old").put("kind", "question").put("origin", "agent").put("summary", "Old?")
        val pc = opened("question", "Which region?", line(90, "checkpoint") { put("fold", JSONObject().put("openRequests", JSONArray().put(open))) })
        assertEquals("old", pc.item().requestId)
        pc.emit(
            JSONObject().put("type", "thread_reset").put("threadId", "thr-r").put("machine", JSONObject().put("nodeId", REMOTE).put("name", "macmini")),
        )
        assertFalse("requestId" in ThreadLogNotes.openRequestLines("thr-r"))
        ThreadLogNotes.record("thr-r", listOf(question("ask-1", "Which region?", seq = 3)))
        assertEquals(listOf("ask-1"), DirectInboxUniFfi.openRequests(ThreadLogNotes.openRequestLines("thr-r")).map { it.requestId })
    }

    @Test
    fun a3_anApprovalShowsItsExplanationAndItsCommand() = runTest {
        val pc = opened("approval", "Run a command", approval("req-1", "Run a command", "rm -r build").put("context", "The old output is in the way."))
        assertTrue("${pc.item()}", "in the way" in pc.item().detail.orEmpty() && "rm -r build" in pc.item().approvalReason.orEmpty())
    }

    @Test
    fun a3_aPageThatGoesAwayDuringAnAnswerLetsGoOfItsRequest() = runTest {
        val pc = opened("approval", "Run a command", approval("req-1", "Run a command", "ls"))
        pc.hold("resolve_request")
        val page = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
        val vm = InboxQueueViewModel(pc.client, page)
        val item = pc.item()
        assertTrue(vm.approve(item, "accept", grouped = false))
        vm.closeRequest(item)
        assertEquals("The answer still needs it", InboxPhase.SUBMITTING, pc.item().requestState)
        page.cancel()
        runCurrent()
        assertEquals(InboxPhase.NEEDS_LOADING, pc.item().requestState)
    }

    @Test
    fun a3_anAnswerWithUndoIsSentAfterItsCardClosed() = runTest {
        val pc = opened("approval", "Run a command", approval("req-1", "Run a command", "ls"))
        val wait = CompletableDeferred<Unit>()
        val vm = InboxQueueViewModel(pc.client, backgroundScope, InboxUndoClock { wait.await() })
        val item = pc.item()
        vm.openRequest(item)
        assertTrue(vm.approve(item, "accept", grouped = true))
        vm.closeRequest(item)
        runCurrent()
        wait.complete(Unit)
        runCurrent()
        assertAnswered(pc, "req-1") { assertEquals("accept", getString("outcome")) }
        assertEquals("What was answered here is not offered again", InboxPhase.RESOLVED, pc.item().requestState)
        assertNull(vm.actions.value.errors[item.id])
    }

    // ---- A4: a summary of a handoff or a secret answers nothing ----

    @Test
    fun a4_aHandoffOrSecretNeedsItsRequest() {
        val handoff = InboxQueueItem(
            "h", InboxQueueKind.HANDOFF, "m", "macmini", "Release", "Solve the captcha", environmentId = "env", requestId = "h1", threadId = "t", canOperate = true,
            handoffActions = setOf(InboxHandoffAction.OPENED), responseCapability = InboxResponseCapability.LIVE,
        )
        assertTrue(handoff.allowsHandoff(InboxHandoffAction.OPENED))
        assertFalse(handoff.copy(responseCapability = InboxResponseCapability.OTHER).allowsHandoff(InboxHandoffAction.OPENED))
        assertFalse(handoff.copy(requestId = null).allowsHandoff(InboxHandoffAction.OPENED))
        val secret = handoff.copy(kind = InboxQueueKind.SECRET, secretCanAnswer = true)
        assertTrue(secret.acceptsSecret(InboxSecretReply.Save("x")))
        assertFalse(secret.copy(responseCapability = InboxResponseCapability.OTHER).acceptsSecret(InboxSecretReply.Save("x")))
        assertFalse(secret.copy(responseCapability = InboxResponseCapability.NOT_RESUMABLE).acceptsSecret(InboxSecretReply.Decline()))
    }

    // ---- A5: what the card says ----

    @Test
    fun a5_aLostAnswerCanBeRetried() = runTest {
        val pc = relayed("resend", "Send failed", resend("resend:run-1", "Send failed"))
        pc.refuse("read_page")
        pc.open()
        assertEquals(InboxPhase.UNREACHABLE, pc.item().requestState)
        pc.accept("read_page")
        pc.client.retryInboxRequest(pc.item().id)
        pc.pump()
        assertEquals(InboxPhase.READY to "resend:run-1", pc.item().requestState to pc.item().requestId)
    }

    @Test
    fun a5_fullAccessIsAnsweredOnTheComputerThatAsks() = runTest {
        val pc = opened("approval", "Allow full access", approval("escalation_1", "Allow full access", "Run without a sandbox"))
        assertEquals(InboxPhase.OWNER_ONLY, pc.item().requestState)
        assertFalse(pc.item().responseCapability == InboxResponseCapability.LIVE)
        pc.inbox(own("approval", "escalation_2"))
        assertEquals("Also on a computer the phone is paired with", InboxPhase.OWNER_ONLY, pc.item().requestState)
    }

    @Test
    fun a5_aProcessThatEndedIsSaidOnlyWhenItEnded() = runTest {
        val gone = question("ask-1", "Which region?").put("responseCapability", "not_resumable")
        val pc = opened("question", "Which region?", gone)
        assertEquals(InboxResponseCapability.NOT_RESUMABLE, pc.item().responseCapability)
        val ui = card(pc)
        assertTrue("${ui.texts()}", ui.has("no longer available"))
    }

    @Test
    fun a5_theCardSaysWhatItWaitsForAndOffersRetry() = runTest {
        val pc = relayed("approval", "Run a command", approval("req-1", "Run a command", "rm -r build"))
        pc.hold("read_page")
        val ui = card(pc)
        assertTrue("Opening the card asks for it: ${ui.texts()}", ui.has("Loading the request from macmini"))
        assertFalse(ui.has("no longer available"))
        assertFalse("Nothing to allow yet", ui.canClick("Allow once"))
        pc.refuse("read_page")
        pc.release("read_page")
        ui.settle()
        assertTrue("${ui.texts()}", ui.has("Couldn't load the request from macmini"))
        assertTrue(ui.canClick("Open thread"))
        pc.accept("read_page")
        ui.click("Retry")
        pc.pump()
        ui.settle()
        assertTrue("${ui.texts()}", ui.has("rm -r build") && ui.canClick("Allow once"))
    }

    @Test
    fun a5_aFullAccessCardNamesTheComputer() = runTest {
        val pc = relayed("approval", "Allow full access", approval("escalation_1", "Allow full access", "Run without a sandbox"))
        val ui = card(pc)
        pc.pump()
        ui.settle()
        assertTrue("${ui.texts()}", ui.has("Answer this in GOAT on macmini"))
        assertFalse(ui.canClick("Allow once"))
    }

    // ---- Helpers ----

    private fun TestScope.relayed(kind: String, title: String, vararg lines: JSONObject): Beta26Computer {
        val pc = Beta26Computer.start(this)
        pc.pages["thr-r"] = page("thr-r", *lines)
        pc.inbox(summary(kind, title))
        return pc
    }

    private fun TestScope.opened(kind: String, title: String, vararg lines: JSONObject): Beta26Computer = relayed(kind, title, *lines).also { it.open() }

    private fun Beta26Computer.items(): List<InboxQueueItem> = client.inboxQueue.value.items
    private fun Beta26Computer.item(): InboxQueueItem = items().single()
    private fun Beta26Computer.open() {
        client.openInboxRequest(item().id)
        pump()
    }

    private fun TestScope.viewModel(pc: Beta26Computer) = InboxQueueViewModel(pc.client, backgroundScope)

    private fun assertAnswered(pc: Beta26Computer, requestId: String, check: JSONObject.() -> Unit) {
        pc.pump()
        val sent = pc.sent("resolve_request")
        assertEquals("${sent}", 1, sent.size)
        val machine = sent.single().optJSONObject("machine")
        assertNotNull("The answer goes to the computer that asked", machine)
        assertEquals(listOf("thr-r", requestId, REMOTE), listOf(sent.single().getString("threadId"), sent.single().getString("requestId"), machine!!.getString("nodeId")))
        sent.single().check()
    }

    private fun card(pc: Beta26Computer): Beta26Ui {
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
        val vm = InboxQueueViewModel(pc.client, scope)
        return Beta26Ui {
            val queue by pc.client.inboxQueue.collectAsState()
            val actions by vm.actions.collectAsState()
            queue.items.firstOrNull()?.let { item ->
                InboxRequestBody(item, false, vm, actions, onApprove = { vm.approve(item, it, grouped = false) }, onOpenThread = {})
            }
        }.also { openUi = it }
    }

    private fun own(kind: String, requestId: String, threadId: String = "thr-o") = JSONObject()
        .put("id", "pending:$threadId:$requestId").put("kind", kind).put("source", "pending_request").put("title", "Title").put("context", "Context")
        .put("from", JSONObject().put("threadId", threadId).put("threadTitle", "Own")).put("status", "open").put("createdAt", AT).put("updatedAt", AT)
        .put("dock", JSONObject().put("threadId", threadId).put("requestId", requestId))
        .put("pending", JSONObject().put("threadId", threadId).put("requestId", requestId))

    private fun resend(id: String, summary: String) = line(5, "request.opened") { put("requestId", id).put("kind", "resend").put("summary", summary) }

    private fun approval(id: String, summary: String, command: String, seq: Long = 5) = line(seq, "request.opened") {
        put("requestId", id).put("kind", "approval").put("summary", summary).put(
            "item",
            JSONObject().put("id", "item-$id").put("type", "approval_request").put("requestKind", "command").put("prompt", command).put(
                "options",
                JSONArray(listOf("accept" to "Allow once", "decline" to "Decline").map { (decision, label) -> JSONObject().put("decision", decision).put("label", label) }),
            ),
        )
    }

    private fun question(id: String, text: String, seq: Long = 5) = line(seq, "request.opened") {
        put("requestId", id).put("kind", "question").put("summary", text).put(
            "item",
            JSONObject().put("id", "item-$id").put("type", "user_input_request").put(
                "questions",
                JSONArray().put(
                    JSONObject().put("id", "region").put("header", "").put("question", text).put(
                        "options", JSONArray(listOf("eu" to "EU", "us" to "US").map { (value, label) -> JSONObject().put("value", value).put("label", label) }),
                    ),
                ),
            ),
        )
    }

    private fun decision(id: String, summary: String) = line(5, "request.opened") {
        put("requestId", id).put("kind", "decision").put("summary", summary).put("context", "All checks are green.").put("recommended", "ship").put(
            "options",
            JSONArray(listOf(Triple("ship", "Ship", "Goes live"), Triple("wait", "Wait", "Stays in beta")).map { (oid, label, then) -> JSONObject().put("id", oid).put("label", label).put("consequence", then) }),
        )
    }

    /** An agent can ask with a summary and no question. The computer then reads the text, and an older one between them lets the text pass only with "answers". */
    @Test
    fun aSummaryWithoutAQuestionIsAnsweredWithWords() = runTest {
        val pc = opened("question", "What should it be called?", line(5, "request.opened") { put("requestId", "ask-1").put("kind", "question").put("origin", "agent").put("summary", "What should it be called?") })
        val item = pc.item()
        val vm = viewModel(pc)
        vm.custom(item, item.questions.single(), "Canary")
        vm.submit(item)
        pc.pump()
        val sent = pc.sent("resolve_request").single()
        assertEquals("answered", sent.getString("outcome"))
        assertEquals("Canary", sent.optString("text"))
        assertEquals("""{"ask-1":"Canary"}""", sent.optJSONObject("answers")?.toString())
    }

    @Test
    fun aSummaryAnsweredByIdGetsTheWordsTwice() = runTest {
        val pc = opened("question", "What should it be called?", line(5, "request.opened") { put("requestId", "ask-1").put("kind", "question").put("origin", "agent").put("summary", "What should it be called?") })
        val id = pc.item().id
        backgroundScope.launch { pc.client.answerInboxQuestion(id, "Canary") }
        pc.pump()
        val sent = pc.sent("resolve_request").single()
        assertEquals("Canary", sent.optString("text"))
        assertEquals("""{"ask-1":"Canary"}""", sent.optJSONObject("answers")?.toString())
    }

    @Test
    fun anEmptyValueInTheListStaysAValue() = runTest {
        val pc = Beta26Computer.start(this)
        val options = JSONArray().put(JSONObject().put("label", "Submit empty value").put("value", "")).put(JSONObject().put("label", "Beta").put("value", "b"))
        val row = own("question", "ask-9")
        row.getJSONObject("pending").put("questions", JSONArray().put(JSONObject().put("id", "note").put("question", "Which note?").put("options", options)))
        pc.inbox(row)
        pc.pump()
        assertEquals(listOf("", "b"), pc.items().single().questions.single().options.map { it.value })
    }
}
