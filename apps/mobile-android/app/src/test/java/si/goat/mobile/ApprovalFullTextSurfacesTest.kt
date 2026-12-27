package si.goat.mobile

import android.app.NotificationManager
import android.content.Context
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.NotificationPrivacyMode
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.push.NotificationReplyActionReceiver
import si.goat.mobile.core.push.NotificationRequestKind
import si.goat.mobile.core.push.PhoneAlertPoster
import si.goat.mobile.core.push.notificationRequestKind
import si.goat.mobile.core.rpc.ThreadLogNotes
import si.goat.mobile.features.inbox.InboxApprovalOption
import si.goat.mobile.features.inbox.InboxQueueItem
import si.goat.mobile.features.inbox.InboxQueueViewModel
import si.goat.mobile.features.inbox.InboxRequestBody
import si.goat.mobile.features.threads.ProviderApprovalDecision
import si.goat.mobile.features.threads.detail.ChildThreadRequest
import si.goat.mobile.features.threads.detail.ThreadChildApprovals
import si.goat.mobile.features.threads.list.ThreadHostAccessStore
import si.goat.mobile.features.threads.detail.ThreadLogFactsStore
import si.goat.mobile.features.threads.detail.collectChildThreadRequests
import si.goat.mobile.features.threads.resolveApprovalPresentation

/** A long command outside its own thread: the Inbox, the cards of a worker, and the buttons of a notification. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "en-w411dp-h891dp-xhdpi", application = android.app.Application::class)
class ApprovalFullTextSurfacesTest {
    private val command = "cd /srv/app && " + (1..12).joinToString(" && ") { "cp build/part-$it.tar dist/part-$it.tar" } + " && rm -rf /tmp/release"
    private val scope by lazy { CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate) }

    @Before
    fun setUp() {
        Dispatchers.setMain(UnconfinedTestDispatcher())
        reset()
    }

    @After
    fun tearDown() {
        scope.cancel()
        reset()
        Dispatchers.resetMain()
    }

    private fun reset() {
        ThreadLogFactsStore.clearAllForTests()
        ThreadLogNotes.forget("thr-w")
        ThreadHostAccessStore.clearForTesting()
        NotificationReplyActionReceiver.clearTestOverrides()
    }

    /** One approval as the list of a computer has it. [prompt] is null when the computer did not find the item. */
    private fun TestScope.listed(prompt: String?, title: String = (prompt ?: command).take(200), context: String = prompt.orEmpty()): Pair<Beta26Computer, InboxQueueItem> {
        val pc = Beta26Computer.start(this)
        val pending = JSONObject().put("threadId", "thr-w").put("requestId", "req-1").put("questions", JSONArray())
        if (prompt != null) pending.put("approval", JSONObject().put("kind", "command").put("prompt", prompt))
        pc.inbox(
            JSONObject().put("id", "pending:thr-w:req-1").put("kind", "approval").put("source", "pending_request").put("title", title)
                .put("context", context).put("from", JSONObject().put("threadId", "thr-w").put("threadTitle", "Builder")).put("status", "open")
                .put("createdAt", Beta26Computer.AT).put("updatedAt", Beta26Computer.AT).put("options", JSONArray())
                .put("dock", JSONObject().put("threadId", "thr-w").put("requestId", "req-1")).put("pending", pending),
        )
        return pc to pc.client.inboxQueue.value.items.single()
    }

    private fun card(pc: Beta26Computer, focus: Boolean, verify: Beta25TestScreen.() -> Unit) {
        val vm = InboxQueueViewModel(pc.client, scope)
        val screen = Beta25TestScreen {
            val queue by pc.client.inboxQueue.collectAsState()
            val actions by vm.actions.collectAsState()
            queue.items.firstOrNull()?.let { InboxRequestBody(it, focus, vm, actions, onApprove = { answer -> vm.approve(it, answer, grouped = !focus) }, onOpenThread = {}) }
        }
        try { screen.settle(); screen.verify() } finally { screen.close() }
    }

    private fun answersInTheParent(item: InboxQueueItem): List<ProviderApprovalDecision> =
        resolveApprovalPresentation(requestsInTheParent(item).single().approval!!).options.map { it.decision }

    private fun requestsInTheParent(item: InboxQueueItem): List<ChildThreadRequest> {
        val threads = listOf(
            ThreadSummary(id = "${Beta26Computer.ENV}::thr-p", title = "Parent", projectName = "", environmentName = "", updatedRelativeLabel = "", environmentId = Beta26Computer.ENV),
            ThreadSummary(id = "${Beta26Computer.ENV}::thr-w", title = "Builder", projectName = "", environmentName = "", updatedRelativeLabel = "", environmentId = Beta26Computer.ENV, parentThreadId = "thr-p"),
        )
        return collectChildThreadRequests("${Beta26Computer.ENV}::thr-p", listOf(item), threads, emptyMap())
    }

    @Test
    fun theInboxShowsTheWholeCommand() = runTest {
        val (pc, item) = listed(command)
        assertEquals(command, item.detail)
        assertEquals(NotificationRequestKind.APPROVAL, item.notificationRequestKind())
        assertTrue(ProviderApprovalDecision.ACCEPT in answersInTheParent(item))
        for (focus in listOf(true, false)) card(pc, focus) { assertTrue("${texts()}", command in texts() && has("Allow once") && !has(CUT)) }
    }

    @Test
    fun aListWithoutTheItemOffersNothingToAllow() = runTest {
        val (pc, item) = listed(null)
        assertNull("Allow in a notification", item.notificationRequestKind())
        assertEquals("Allow in the parent thread", listOf(ProviderApprovalDecision.DECLINE), answersInTheParent(item))
        for (focus in listOf(true, false)) card(pc, focus) {
            assertTrue("${texts()}", has(CUT) && has("Decline") && has("Open thread"))
            assertFalse("${texts()}", texts().any { it.startsWith("Allow") })
        }
    }

    /** Marked by a newer computer, or without its middle. */
    @Test
    fun aMarkedTextInTheListOffersNothingToAllow() = runTest {
        val marked = command.take(165).trimEnd() + "…"
        val middleLeftOut = command.take(60) + "\n… [70000 bytes left out] …\n" + command.takeLast(60)
        val cutByPi = "make all\n... 812 more characters not shown (sha256 " + "0f".repeat(32) + ")"
        for (item in listOf(
            listed(null, title = marked).second, listed(null, title = marked, context = "The disk is full.").second, listed(middleLeftOut).second, listed(cutByPi, title = "make all").second,
            listed("make all\n… [70000 bytes left out] …", title = "make all").second, listed("… [70000 bytes left out] …\nmake all", title = "make all").second,
        )) {
            assertNull(item.notificationRequestKind())
            assertEquals(listOf(ProviderApprovalDecision.DECLINE), answersInTheParent(item))
        }
    }

    /** The computer did not find the item. The list does not say so, but the thread on this phone names it. */
    @Test
    fun aListedApprovalWithoutItsItemOffersNothingToAllow() = runTest {
        fun opened(itemId: String?) = JSONObject().put("type", "request.opened").put("seq", 5).put("at", Beta26Computer.AT).put("requestId", "req-1")
            .put("kind", "approval").put("runId", "run-1").put("summary", "Screen tool").putOpt("itemId", itemId)
        val (pc, _) = listed(null, title = "Screen tool")
        fun now() = pc.client.inboxQueue.value.items.single()
        ThreadLogNotes.record("thr-w", listOf(opened(itemId = null)))
        assertEquals("an agent's own approval has no item", NotificationRequestKind.APPROVAL, now().notificationRequestKind())
        card(pc, focus = true) {
            assertTrue("${texts()}", settleUntil { has("Allow once") } && !has(CUT))
            ThreadLogNotes.forget("thr-w")
            ThreadLogNotes.record("thr-w", listOf(opened("approval:1")))
            pc.pump()
            assertTrue("${texts()}", settleUntil { has(CUT) })
            assertTrue("${texts()}", texts().none { it.startsWith("Allow") } && has("Decline") && has("Open thread"))
        }
        assertNull("Allow in a notification", now().notificationRequestKind())
        assertEquals("Allow in the parent thread", listOf(ProviderApprovalDecision.DECLINE), answersInTheParent(now()))
        workerCard(now()) { assertTrue("${texts()}", has(CUT) && has("Decline") && texts().none { it.startsWith("Allow") }) }
    }

    /** Title and explanation are whole, so only the command itself can say that a part is missing. */
    @Test
    fun aCutCommandUnderAWholeTitleOffersNothingToAllow() = runTest {
        val why = "The disk is full."
        val atTheLimit = "echo ".repeat(900).take(4_000).trimEnd().padEnd(4_000, 'x')
        val start = command.take(200).trimEnd().padEnd(200, 'x')
        val cut = listOf(
            "its middle was left out" to listed(command.take(60) + "\n… [70000 bytes left out] …\n" + command.takeLast(60), title = "Run a command", context = why),
            "the list ends at 4,000 characters" to listed(atTheLimit, title = "Run a command", context = why),
            "the command is only the title" to listed(start, title = start, context = why),
        )
        for ((reason, row) in cut) {
            assertNull(reason, row.second.notificationRequestKind())
            assertEquals(reason, listOf(ProviderApprovalDecision.DECLINE), answersInTheParent(row.second))
            card(row.first, focus = true) { assertTrue("$reason: ${texts()}", has(CUT) && has("Decline") && texts().none { it.startsWith("Allow") }) }
        }
        val whole = listed(atTheLimit.dropLast(1), title = "Run a command", context = why).second
        assertEquals("one character less is whole", NotificationRequestKind.APPROVAL, whole.notificationRequestKind())
    }

    /** On the real card in the parent thread. No computer sends whether a request can still be answered, so the text alone has to decide. */
    @Test
    fun theCardOfAWorkerOffersNothingToAllowForACutText() = runTest {
        val long = "echo ".repeat(900).take(4_000).trimEnd().padEnd(4_000, 'x')
        val cut = listOf(listed(null).second, listed(null, title = command.take(165).trimEnd() + "…").second, listed(long).second, listed(command.take(60) + "\n… [70000 bytes left out] …\n" + command.takeLast(60)).second)
        for (item in cut.flatMap { listOf(it, it.copy(responseCapability = null), it.copy(approvalOptions = null), it.copy(approvalOptions = ANY_ANSWER)) }) {
            workerCard(item) {
                assertTrue("${texts()}", has("Decline") && has(CUT))
                assertTrue("${texts()}", texts().none { it.startsWith("Allow") || it.startsWith("Always") })
            }
        }
        workerCard(listed(command).second.copy(responseCapability = null)) { assertTrue("a whole one can be allowed: ${texts()}", command in texts() && has("Allow once") && !has(CUT)) }
    }

    private fun workerCard(item: InboxQueueItem, verify: Beta25TestScreen.() -> Unit) {
        val screen = Beta25TestScreen { ThreadChildApprovals(requestsInTheParent(item), onRespond = { _, _ -> }, onOpenWorker = {}) }
        try { screen.settle(); screen.verify() } finally { screen.close() }
    }

    /** The list never says that a script waits, or for which call. The open card reads the thread, and until then nothing can be allowed. */
    @Test
    fun theInboxShowsTheCallOfAScript() = runTest {
        val asked = "Allow this agent to write?"
        val reason = "The agent wants to write. Approve: this exact single call only. Decline: not in this run."
        val (pc, item) = listed(asked, context = reason)
        assertNull("Allow in a notification", item.notificationRequestKind())
        assertEquals(listOf(ProviderApprovalDecision.DECLINE), answersInTheParent(item))
        pc.pages["thr-w"] = Beta26Computer.page(
            "thr-w",
            JSONObject().put("type", "request.opened").put("seq", 5).put("at", Beta26Computer.AT).put("requestId", "req-1").put("runId", "run-1").put("kind", "approval")
                .put("summary", asked).put("context", reason)
                .put("codeCellApproval", JSONObject().put("blockedPath", "github.create_issue").put("blockedLine", 7).put("blockedArgsSummary", "title: Bug… (truncated)"))
                .put("item", JSONObject().put("id", "req-1").put("type", "approval_request").put("requestKind", "permission").put("prompt", asked).put("reason", reason)),
        )
        card(pc, focus = true) {
            assertTrue("${texts()}", settleUntil { pc.pump(); has("github.create_issue") })
            assertTrue("${texts()}", texts().containsAll(listOf("Blocked call, line 7", "title: Bug… (truncated)", ARGUMENTS_CUT)))
            assertTrue("the person can still allow it: ${texts()}", has("Allow once") && !has(CUT))
        }
        workerCard(pc.client.inboxQueue.value.items.single()) { assertTrue("${texts()}", has("github.create_issue") && has(ARGUMENTS_CUT) && has("Allow once")) }
    }

    @Test
    fun aWholeContextInTheListCanBeAllowed() = runTest {
        val marked = command.take(165).trimEnd() + "…"
        val (pc, item) = listed(null, title = marked, context = "$command\n\nThe disk is full.")
        assertEquals(NotificationRequestKind.APPROVAL, item.notificationRequestKind())
        assertTrue(ProviderApprovalDecision.ACCEPT in answersInTheParent(item))
        for (focus in listOf(true, false)) card(pc, focus) {
            assertTrue("${texts()}", texts().any { command in it } && has("Allow once") && !has(CUT))
            assertFalse("${texts()}", texts().any { marked in it })
        }
    }

    /** The list ends a text at 4,000 characters. */
    @Test
    fun aTextAtTheLimitOfTheListOffersNothingToAllow() = runTest {
        val (_, item) = listed("echo ".repeat(900).take(4_000).trimEnd().padEnd(4_000, 'x'))
        assertNull(item.notificationRequestKind())
        assertEquals(listOf(ProviderApprovalDecision.DECLINE), answersInTheParent(item))
    }

    /** The same three holes in the list: a cut context, a text that stands later in it, and an older computer. */
    @Test
    fun aContextInTheListIsNoProofByItself() = runTest {
        val marked = command.take(165).trimEnd() + "…"
        val cases = listOf(
            "Run this script?" to "$command && ".repeat(20).take(4_000), "Request" to "$command && ".repeat(20).take(3_300).trimEnd() + "…",
            marked to "As we said: $command\n\nThe disk is full.", command.take(200) to "$command\n\nThe disk is full.",
        )
        for ((title, context) in cases) {
            val (pc, item) = listed(null, title = title, context = context)
            assertNull(item.notificationRequestKind())
            assertEquals(listOf(ProviderApprovalDecision.DECLINE), answersInTheParent(item))
            card(pc, focus = true) {
                assertTrue("${texts()}", has(CUT) && texts().none { it.startsWith("Allow") })
                assertTrue("both are there: ${texts()}", texts().any { it == title.trim() } && texts().any { it == context.trim() })
            }
            workerCard(item) { assertTrue("both are there: ${texts()}", texts().any { it == title.trim() } && texts().any { it == context.trim() }) }
        }
    }

    @Test
    fun aNotificationNeverAllowsALongCommand() = runTest {
        val context = RuntimeEnvironment.getApplication()
        shadowOf(context).grantPermissions(android.Manifest.permission.POST_NOTIFICATIONS)
        val manager = context.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        fun buttons(event: String, text: String, isCut: Boolean): List<String> {
            val frame = JSONObject().put("type", "phone_alert").put("eventId", event).put("kind", "needs_you").put("threadId", "thr-w").put("requestId", "req-$event")
                .put("viaPush", false).put("title", "Builder").put("detail", "approval").put("preview", text)
            if (isCut) frame.put("bodyCut", true)
            val before = manager.activeNotifications.map { it.tag }.toSet()
            PhoneAlertPoster(context, foreground = { false }).onFrame(Beta26Computer.ENV, frame.toString(), NotificationPrivacyMode.FULL)
            val posted = manager.activeNotifications.first { it.tag !in before && it.notification.extras.getString("goat.request") == "req-$event" }
            return posted.notification.actions.orEmpty().map { it.title.toString() }
        }
        assertEquals("a short one can be allowed", listOf("Approve", "Deny"), buttons("a", "ls", isCut = false))
        assertEquals("the summary of an older computer", emptyList<String>(), buttons("b", command.take(200), isCut = false))
        assertEquals("a newer one says so", emptyList<String>(), buttons("c", "ls", isCut = true))
        assertEquals("a marked summary", emptyList<String>(), buttons("d", command.take(165).trimEnd() + "…", isCut = false))
        assertEquals("cut by the engine", emptyList<String>(), buttons("e", "ls\n... 812 more characters not shown (sha256 " + "0f".repeat(32) + ")", isCut = false))
    }

    private companion object {
        const val ARGUMENTS_CUT = "The arguments are cut short. The call may hold more than what is shown here."
        val ANY_ANSWER = listOf(InboxApprovalOption("accept", "Allow once"), InboxApprovalOption("acceptForSession", "Allow session"), InboxApprovalOption("decline", "Decline"))
        const val CUT = "This text may be incomplete. You can approve it once the whole request is shown."
    }
}
