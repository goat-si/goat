package si.goat.mobile

import java.io.File
import javax.xml.parsers.DocumentBuilderFactory
import kotlinx.coroutines.CompletableDeferred
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotSame
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.ThreadFeedInputIntent
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.detail.ThreadBranchController
import si.goat.mobile.features.threads.detail.ThreadBranchEditSheet
import si.goat.mobile.features.threads.detail.ThreadBranchFilePlan
import si.goat.mobile.features.threads.detail.ThreadBranchParent
import si.goat.mobile.features.threads.detail.ThreadDetailScreen
import si.goat.mobile.features.threads.detail.ThreadForkPoint
import si.goat.mobile.features.threads.detail.ThreadLogFactsStore
import si.goat.mobile.features.threads.detail.ThreadMessageBranchSwitcherPill
import si.goat.mobile.features.threads.detail.ThreadRewoundBranchBanner
import si.goat.mobile.features.threads.detail.ThreadScreenSession
import si.goat.mobile.features.threads.detail.ThreadUserMessageBranchFooterActions
import si.goat.mobile.navigation.GoatThreadRef

/** Android Beta .23 lane A7: edit, fork and branch switching on a message (web PR #6159, iOS build 23). */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi", instrumentedPackages = ["si.goat.mobile.beta23branching"])
class Beta23ConversationBranchingTest : Beta23BranchingHarness() {
    private val hash = "a".repeat(64)
    private fun messages() = ThreadLogFactsStore.branchMessagesFor(rawThread)
    private fun branches() = ThreadLogFactsStore.branchesFor(rawThread)
    private fun item(client: BranchClient, id: String): ThreadFeedItem = client.thread.value!!.items.first { it.id == id }

    // ---- Which messages are steers ----

    @Test
    fun aSteerModeMessageThatStartsATurnStaysEditable() {
        // The phone still thinks r1 runs: its end is on no loaded page.
        load(listOf(accepted(1, "m1"), started(2, "r1", "m1"), accepted(3, "m2", mode = "steer", extra = ""","startsRun":true""")))
        assertEquals("It never was a steer, not even before the turn starts", emptySet<String>(), messages().steerMessageIds)
        val page = load(listOf(
            accepted(1, "m1"), started(2, "r1", "m1"), accepted(3, "m2", mode = "steer", extra = ""","startsRun":true"""),
            delivered(4, "m2", "r2", "turn"), started(5, "r2", "m2"), answered(6, "r2"),
        ))
        assertEquals(setOf("m1", "m2"), messages().editableMessageIds)
        assertEquals("r2", messages().runIdByMessageId["m2"])
        assertEquals(ThreadFeedInputIntent.NORMAL, page.items.first { it.id == "m2" }.intent)
    }

    @Test
    fun aSteerIntoARunningTurnIsNotEditableAndHasNoSwitcher() {
        val lines = branchedLines() + listOf(
            accepted(15, "s1", mode = "steer"), delivered(16, "s1", "r3", "steer"),
            accepted(17, "s2"), """{"seq":18,"type":"input.steering","inputId":"s2","runId":"r3"}""",
        )
        val client = BranchClient(load(lines))
        assertEquals(setOf("s1", "s2"), messages().steerMessageIds)
        assertEquals(setOf("m1", "m2", "m3"), messages().editableMessageIds)
        val controls = controller(client)
        hostStatus(env, branching)
        for (steer in listOf("s1", "s2")) {
            assertNull(controls.state.value.editRunId(steer))
            assertNull("$steer sits inside r3, which has versions", controls.state.value.siblings(steer))
            assertNull(controls.state.value.forkPoint(steer))
        }
        assertEquals(listOf("r2", "r3"), controls.state.value.siblings("m3")?.runIds)
    }

    @Test
    fun aDeclinedSteerThatStartsItsOwnTurnIsEditableAgain() {
        val declined = listOf(
            accepted(1, "m1"), started(2, "r1", "m1"), accepted(3, "m2", mode = "steer"),
            """{"seq":4,"type":"input.steering","inputId":"m2","runId":"r1"}""", delivered(5, "m2", "r1", "steer", outcome = "declined"),
        )
        load(declined)
        assertFalse("It waits for a turn", "m2" in messages().editableMessageIds)
        load(declined + listOf(finished(6, "r1"), started(7, "r2", "m2"), delivered(8, "m2", "r2", "turn")))
        assertTrue("m2" in messages().editableMessageIds)
        assertEquals(emptySet<String>(), messages().steerMessageIds)
    }

    @Test
    fun onlyWhatAPersonWroteCanBeEdited() {
        load(listOf(accepted(1, "m1"), started(2, "r1", "m1"), accepted(3, "kid", from = "child"), started(4, "r2", "kid")))
        assertEquals(setOf("m1"), messages().editableMessageIds)
        // An engine that repeats the prompt shows the repeat in place of the input, under the message's id.
        load(listOf(
            """{"seq":1,"type":"run.started","runId":"r9","inputIds":[]}""",
            """{"seq":2,"type":"item.completed","runId":"r9","item":{"id":"i9","messageId":"echo","type":"user_message","text":"Hi","createdBy":"user"}}""",
            """{"seq":3,"type":"item.completed","runId":"r9","item":{"id":"i10","messageId":"push","type":"user_message","text":"More","createdBy":"user","inputIntent":"steer"}}""",
        ), thread = "echoes")
        val echoes = ThreadLogFactsStore.branchMessagesFor("echoes")
        assertTrue("echo" in echoes.editableMessageIds)
        assertFalse("push" in echoes.editableMessageIds)
        assertTrue("push" in echoes.steerMessageIds)
    }

    // ---- The branch tree on partial pages ----

    @Test
    fun aPageFromTheMiddleOfAThreadInventsNoVersions() {
        load(listOf(
            accepted(50, "m5"), started(51, "r5", "m5"), finished(52, "r5"),
            switched(53, null, before = "r1"), accepted(54, "n1"), started(55, "r9", "n1"), answered(56, "r9"),
        ))
        assertEquals("r5 did not start the thread, r1 did", listOf("r1", "r9"), branches().siblingsByRunId["r9"]?.runIds)
        assertEquals(ThreadBranchParent.NotLoaded, messages().parentByRunId["r5"])
    }

    @Test
    fun aBranchThatIsNotLoadedKeepsThePageVisibleAndIsPagedIn() {
        val tail = listOf(accepted(50, "m5"), started(51, "r5", "m5"), answered(52, "r5"), finished(53, "r5"), switched(54, "r1"))
        val page = load(tail)
        assertTrue(branches().isActiveBranchMissing)
        assertTrue("Hiding r5 would leave a blank page", page.items.all(branches()::isVisible))
        assertEquals("r5", branches().rejoinRunId)

        val client = BranchClient(page)
        var pages = 0
        client.older = {
            pages += 1
            val older = listOf("""{"seq":1,"type":"thread.created"}""", accepted(2, "m1"), started(3, "r1", "m1"), answered(4, "r1"), finished(5, "r1"))
            client.thread.value = load(older + tail, more = false)
        }
        val controls = controller(client)
        assertEquals("The thread does not know of older pages yet", 0, pages)
        client.thread.value = page.copy(hasMoreHistory = true)
        settle()
        assertEquals(1, pages)
        assertFalse(controls.state.value.projection.isActiveBranchMissing)
        assertFalse("Now that r1 is here, r5 is another branch", branches().isVisible(item(client, "m5")))
    }

    // ---- Which computers offer it ----

    @Test
    fun theControlsFollowEveryHostStatus() {
        val client = BranchClient(load(branchedLines()))
        shown(controller(client), { ThreadUserMessageBranchFooterActions(item(client, "m3")); ThreadMessageBranchSwitcherPill("m3") }) {
            assertFalse("Nothing is known yet", has("Edit message") || has("Branch 2 of 2"))
            hostStatus(env)
            assertFalse("An older computer leaves the field out", has("Edit message") || has("Branch 2 of 2"))
            hostStatus(env, ""","machine":{"nodeId":"n","name":"Peer"}$branching""")
            assertFalse("That status is about another machine", has("Edit message"))
            hostStatus(env, branching)
            assertTrue("It has to appear without opening the thread again", has("Edit message") && has("Branch 2 of 2"))
            client.setOnline(env, false)
            assertFalse(has("Edit message") || has("Branch 2 of 2"))
            client.setOnline(env, true)
            assertTrue(has("Edit message"))
            hostStatus(env)
            assertFalse("The computer came back with an older build", has("Edit message"))
            assertTrue("Fork makes a new thread and works on older computers", has("Fork"))
        }
    }

    @Test
    fun aComputerThatSpokeBeforeTheThreadOpenedIsAskedAgain() {
        val client = BranchClient(load(branchedLines()))
        val controls = controller(client)
        assertEquals(listOf("+subscribe_host_status@$env"), client.subscriptions)
        hostStatus(env, branching)
        assertEquals("The question ends with its answer", "-sub-1@$env", client.subscriptions.last())
        assertTrue(controls.state.value.canUseControls)
        controller(client)
        assertEquals("A known computer is not asked", 2, client.subscriptions.size)
    }

    @Test
    fun aRelayedThreadNeedsTheRemoteFlagOfTheComputerInBetween() {
        val client = BranchClient(load(branchedLines()), relayed = true)
        val controls = controller(client)
        fun offered() = controls.state.value.editRunId("m3") != null
        hostStatus(env, branching + remoteBranching)
        assertFalse("The phone does not talk to that machine itself", offered())
        hostStatus(hub, branching)
        assertFalse("An older hub refuses frames that name a machine", offered())
        hostStatus(hub, branching + remoteBranching)
        assertTrue(offered())
        client.setOnline(hub, false)
        assertFalse(offered())
    }

    @Test
    fun aPhoneThatMayOnlyReadGetsNoControls() {
        val client = BranchClient(load(branchedLines()))
        val controls = controller(client, canOperate = false)
        hostStatus(env, branching)
        assertNull(controls.state.value.editRunId("m3"))
        assertNull(controls.state.value.siblings("m3"))
        shown(controls, { ThreadUserMessageBranchFooterActions(item(client, "m3")) }) { assertFalse(has("Fork")) }
        controls.fork(item(client, "m3"))
        settle()
        assertTrue(client.forks.isEmpty())
    }

    // ---- Footer, switcher, banner ----

    @Test
    fun theFooterAndTheSwitcherRestWhileATurnRuns() {
        val client = BranchClient(load(branchedLines(), streaming = true))
        shown(controller(client), { ThreadUserMessageBranchFooterActions(item(client, "m3")); ThreadMessageBranchSwitcherPill("m3") }) {
            hostStatus(env, branching)
            for (label in listOf("Edit message", "Fork", "Previous branch")) assertFalse("$label while a turn runs", isEnabled(label))
            client.thread.value = client.thread.value!!.copy(isStreaming = false)
            for (label in listOf("Edit message", "Fork", "Previous branch")) assertTrue(label, isEnabled(label))
            assertFalse("m3 is the newest version", isEnabled("Next branch"))
            val reply = CompletableDeferred<CoreActionResult>()
            client.result = { reply.await() }
            press("Previous branch")
            assertEquals(listOf("r2"), client.switches)
            for (label in listOf("Edit message", "Fork", "Previous branch")) assertFalse("$label during a switch", isEnabled(label))
            reply.complete(CoreActionResult.Rejected("The branch is busy."))
            assertTrue(isEnabled("Previous branch"))
            assertEquals(listOf("The branch is busy."), feedback)
        }
    }

    @Test
    fun forkStartsBeforeTheMessageAndCarriesItAsTheDraft() {
        val client = BranchClient(load(branchedLines()))
        val controls = controller(client)
        shown(controls, { ThreadUserMessageBranchFooterActions(item(client, "m1")) }) {
            assertFalse(isEnabled("Fork"))
            assertTrue("The reason is read out", has("Not available on the first message"))
        }
        shown(controls, { ThreadUserMessageBranchFooterActions(item(client, "m3")) }) { press("Fork") }
        assertEquals("The host forks at the end of a turn", listOf("r1"), client.forks)
        assertEquals(listOf("$env::forked"), opened)
        assertEquals("Use Kotlin", drafts.get("$env::forked").draftText)

        load(listOf(accepted(50, "m5"), started(51, "r5", "m5")), thread = "partial")
        assertEquals(ThreadBranchParent.NotLoaded, ThreadLogFactsStore.branchMessagesFor("partial").parentOf("m5"))
        client.result = { CoreActionResult.Rejected("No space left.") }
        controls.fork(item(client, "m3"))
        assertEquals(listOf("No space left."), feedback)
        assertEquals("A failed fork opens nothing", 1, opened.size)
        assertEquals(ThreadForkPoint.After("r1"), controls.state.value.forkPoint("m3"))
    }

    @Test
    fun theBannerShowsTheWayBackUntilAMessageIsSent() {
        val rewound = branchedLines() + switched(15, "r1", before = "r3")
        val client = BranchClient(load(rewound))
        val controls = controller(client)
        shown(controls, { ThreadRewoundBranchBanner(controls) }) {
            assertFalse("Return would be refused", has("Return"))
            hostStatus(env, branching)
            assertTrue(hasPart("Rewound to an earlier point"))
            press("Return")
            assertEquals("The branch that was open last", listOf("r3"), client.switches)
            client.thread.value = load(rewound + listOf(accepted(16, "m4"), started(17, "r4", "m4")))
            assertFalse(hasPart("Rewound"))
        }
    }

    // ---- Edit ----

    @Test
    fun aRefusedEditKeepsWhatWasTyped() {
        val client = BranchClient(load(branchedLines()))
        val controls = controller(client)
        hostStatus(env, branching)
        shown(controls, { ThreadUserMessageBranchFooterActions(item(client, "m3")); ThreadBranchEditSheet(controls) }) {
            press("Edit message")
            assertEquals("Use Kotlin", typed())
            assertTrue("Files stay as they are", hasPart("Files and external actions"))
            type(" ")
            assertFalse(isEnabled("Resend"))
            type("Use Kotlin 2")
            client.result = { CoreActionResult.Unavailable("Host is not connected.") }
            press("Resend")
            assertEquals(listOf<Pair<String, String?>>("r3" to "Use Kotlin 2"), client.rewinds)
            assertTrue(has("Host is not connected."))
            assertEquals("Use Kotlin 2", typed())
            client.result = { throw IllegalStateException("boom") }
            press("Resend")
            assertTrue(has("Could not rewind conversation"))
            client.setOnline(env, false)
            assertFalse(isEnabled("Resend"))
            assertTrue(hasPart("Your text stays here"))
            client.setOnline(env, true)
            client.result = { CoreActionResult.Accepted }
            press("Resend")
            assertNull("The host took it", controls.edit)
            assertTrue("The sheet shows its own errors", feedback.isEmpty())
        }
    }

    @Test
    fun anEditKnowsWhetherItWouldLoseWords() {
        val controls = controller(BranchClient(load(branchedLines())))
        hostStatus(env, branching)
        controls.beginEdit("m3", "Use Kotlin")
        assertFalse(controls.edit!!.hasEdits)
        shown(controls, { ThreadBranchEditSheet(controls) }) {
            type("Use Kotlin 2")
            assertTrue(controls.edit!!.hasEdits)
            press("Cancel")
            assertEquals("Cancel asks first", "Use Kotlin 2", controls.edit?.draft?.text)
        }
    }

    @Test
    fun aSendWhoseAnswerGotLostIsNotSentTwice() {
        val client = BranchClient(load(branchedLines()))
        val controls = controller(client)
        hostStatus(env, branching)
        controls.beginEdit("m3", "Use Kotlin 2")
        client.result = { CoreActionResult.Unavailable("The computer did not answer.") }
        shown(controls, { ThreadBranchEditSheet(controls) }) {
            press("Resend")
            assertTrue(isEnabled("Resend"))
            // It had arrived after all. The log says so once the connection is back.
            client.thread.value = load(branchedLines() + listOf(
                switched(15, "r1", before = "r3"), accepted(16, "m4", "Use Kotlin 2"), started(17, "r4", "m4"), finished(18, "r4"),
            ))
            assertFalse("The prompt would run a second time", isEnabled("Resend"))
            assertTrue(hasPart("already has a newer version"))
            assertEquals("Use Kotlin 2", typed())
        }
        assertEquals(1, client.rewinds.size)
    }

    @Test
    fun aTurnThatStartsMeanwhileHoldsTheEdit() {
        val client = BranchClient(load(branchedLines()))
        val controls = controller(client)
        hostStatus(env, branching)
        controls.beginEdit("m3", "Use Kotlin")
        shown(controls, { ThreadBranchEditSheet(controls) }) {
            client.thread.value = client.thread.value!!.copy(isStreaming = true)
            assertFalse(isEnabled("Resend"))
            assertTrue(has("Stop the current turn before you resend."))
            press("Cancel")
            assertNull(controls.edit)
        }
        controls.beginEdit("m3", "Use Kotlin")
        assertNull("Edit does not open while a turn runs", controls.edit)
    }

    // ---- Files ----

    private fun checkpoints(vararg turns: String) = CoreValueResult.Success("""{"type":"vcs_diff","diff":{"state":"ready","turns":[${turns.joinToString(",")}]}}""")
    private val twoCheckpoints = checkpoints("""{"turn":0,"runId":null,"status":"ready"}""", """{"turn":1,"runId":"r1","status":"ready"}""")
    private fun plan(hash: String, extra: String = "") = CoreValueResult.Success(
        """{"type":"checkpoint_restore","answer":{"status":"planned","plan":{"checkpointId":"turn:1","planHash":"$hash","created":[{"path":"a"}],""" +
            """"modified":[{"path":"b"},{"path":"c"}],"deleted":[],"dirtyConflicts":["c"]$extra}}}""",
    )
    private val restoreSwitch = "Also restore changed files to this point"

    @Test
    fun filesAreOnlyOfferedByAComputerThatSaysSo() {
        val client = BranchClient(load(branchedLines()))
        client.answer = { method, _ -> if (method == "vcs_diff") twoCheckpoints else plan(hash) }
        val controls = controller(client)
        hostStatus(env, branching)
        controls.beginEdit("m3", "Use Kotlin")
        shown(controls, { ThreadBranchEditSheet(controls) }) {
            assertFalse(has(restoreSwitch))
            assertTrue("An older computer is not even asked", client.calls.isEmpty())
            hostStatus(env, branching + remoteBranching)
            assertTrue("The status can arrive while the sheet is open", has(restoreSwitch))
        }
    }

    @Test
    fun restoringFilesSendsTheTurnWithTheHashOfThePlanThatWasShown() {
        val client = BranchClient(load(branchedLines()), relayed = true)
        client.answer = { method, _ ->
            when (method) { "vcs_diff" -> twoCheckpoints; "checkpoint_restore" -> plan(hash); else -> CoreValueResult.Success("""{"checkpointRestore":{"status":"restored"}}""") }
        }
        val controls = controller(client)
        hostStatus(hub, branching + remoteBranching)
        controls.beginEdit("m3", "Use Kotlin")
        shown(controls, { ThreadBranchEditSheet(controls) }) {
            press(restoreSwitch)
            assertTrue(hasPart("1 new · 2 changed · 0 removed"))
            assertTrue("Edits made outside GOAT would be lost", hasPart("will be overwritten: 1"))
            assertFalse("Now the files do go back", hasPart("Files and external actions"))
            press("Restore files & resend")
            assertNull(controls.edit)
        }
        val dryRun = client.params("checkpoint_restore").single()
        assertEquals("turn:1", dryRun.getString("checkpointId"))
        assertTrue(dryRun.getBoolean("dryRun"))
        val sent = client.params("rewind_branch").single()
        assertEquals(listOf("r3", "Use Kotlin", 1, hash), listOf("targetRunId", "newText", "restoreCheckpointTurn", "expectedPlanHash").map(sent::get))
        assertTrue("The plain rewind has no place for files", client.rewinds.isEmpty())
        for ((transport, method, params) in client.calls) {
            assertEquals("$method goes through the hub", hub, transport)
            assertEquals("$method names the machine", env, params.getJSONObject("machine").getString("nodeId"))
            assertEquals(rawThread, params.getString("threadId"))
        }
        assertEquals("Only the write has a request id: the host refuses unknown fields", listOf(false, false, true), client.requestIds.map { it != null })
    }

    @Test
    fun aRefusedPlanStillLetsThePersonSendWithoutFiles() {
        val client = BranchClient(load(branchedLines()))
        val refusals = listOf(
            CoreValueResult.Failure("checkpoint_restore is only supported on a direct local host.", errorCode = "local_ui_only"),
            CoreValueResult.Success("""{"answer":{"status":"refused","refusal":{"reason":"busy","message":"The thread is running."}}}"""),
            plan(hash, ""","restoreBlocked":{"reason":"sharedWorkspace","message":"Another thread uses this folder."}"""),
            CoreValueResult.Success("""{"answer":{"status":"planned","plan":{}}}"""),
        )
        val expected = listOf("direct local host", "The thread is running.", "Another thread uses this folder.", "Couldn't prepare the preview.")
        var next = 0
        client.answer = { method, _ -> if (method == "vcs_diff") twoCheckpoints else refusals[next++] }
        val controls = controller(client)
        hostStatus(env, branching + remoteBranching)
        controls.beginEdit("m3", "Use Kotlin 2")
        shown(controls, { ThreadBranchEditSheet(controls) }) {
            for (message in expected) {
                press(restoreSwitch)
                assertTrue(message, hasPart(message))
                assertEquals("Use Kotlin 2", typed())
                assertFalse(controls.edit!!.restoresFiles)
            }
            press("Resend")
        }
        assertEquals(listOf<Pair<String, String?>>("r3" to "Use Kotlin 2"), client.rewinds)
        assertTrue(client.params("rewind_branch").isEmpty())
    }

    @Test
    fun aRestoreRefusedInsideAnAcceptedAnswerIsNotASuccess() {
        val client = BranchClient(load(branchedLines()))
        val newer = "b".repeat(64)
        var plans = 0
        var refusal = """{"reason":"stalePlan","message":"Files changed."}"""
        client.answer = { method, _ ->
            when (method) {
                "vcs_diff" -> twoCheckpoints
                "checkpoint_restore" -> plan(if (plans++ == 0) hash else newer)
                else -> CoreValueResult.Success("""{"value":{"checkpointRestore":{"status":"refused","refusal":$refusal}}}""")
            }
        }
        val controls = controller(client)
        hostStatus(env, branching + remoteBranching)
        controls.beginEdit("m3", "Use Kotlin 2")
        shown(controls, { ThreadBranchEditSheet(controls) }) {
            press(restoreSwitch)
            press("Restore files & resend")
            assertTrue("The new plan has to be looked at first", hasPart("Files changed since the preview"))
            assertEquals(newer, (controls.edit!!.plan as ThreadBranchFilePlan.Ready).hash)
            refusal = """{"reason":"busy","message":"The thread is running."}"""
            press("Restore files & resend")
            assertTrue(has("The thread is running."))
            assertEquals("Use Kotlin 2", typed())
        }
        assertEquals(listOf(hash, newer), client.params("rewind_branch").map { it.getString("expectedPlanHash") })
    }

    @Test
    fun sendWaitsForThePlan() {
        val client = BranchClient(load(branchedLines()))
        val reply = CompletableDeferred<CoreValueResult<String>>()
        client.answer = { method, _ -> if (method == "vcs_diff") twoCheckpoints else reply.await() }
        val controls = controller(client)
        hostStatus(env, branching + remoteBranching)
        controls.beginEdit("m3", "Use Kotlin")
        shown(controls, { ThreadBranchEditSheet(controls) }) {
            press(restoreSwitch)
            assertFalse(isEnabled("Restore files & resend"))
            press(restoreSwitch)
            assertTrue("Turning it off is always possible", isEnabled("Resend"))
            reply.complete(plan(hash))
            assertFalse("A late plan must not turn it on again", controls.edit!!.restoresFiles)
        }
    }

    @Test
    fun theCheckpointIsTheOneOfTheTurnBefore() {
        fun turn(parent: ThreadBranchParent, answer: CoreValueResult.Success<String> = twoCheckpoints) =
            ThreadBranchController.readyCheckpointTurn(JSONObject(answer.value), parent)
        assertEquals(0, turn(ThreadBranchParent.Start))
        assertEquals(1, turn(ThreadBranchParent.Run("r1")))
        assertNull(turn(ThreadBranchParent.Run("r2")))
        assertNull(turn(ThreadBranchParent.NotLoaded))
        assertNull(turn(ThreadBranchParent.Run("r1"), checkpoints("""{"turn":1,"runId":"r1","status":"running"}""")))
        assertNull(turn(ThreadBranchParent.Start, checkpoints("""{"turn":1,"runId":"r1","status":"ready"}""")))
    }

    // ---- The thread screen ----

    @Test
    fun aHalfWrittenEditOutlivesTheScreenAndEndsWithTheThread() {
        val session = ThreadScreenSession(BranchClient(load(branchedLines())), key, drafts, RuntimeEnvironment.getApplication().resources)
        val first = ThreadBranchController.of(session) { controller(BranchClient(load(branchedLines()))) }
        assertSame("Turning the phone builds the screen again", first, ThreadBranchController.of(session) { error("A second controller") })
        session.close()
        settle()
        assertNotSame(first, ThreadBranchController.of(session) { controller(BranchClient(load(branchedLines()))) })
    }

    @Test
    fun theOpenThreadOffersEditOnceItsComputerDoes() {
        val client = BranchClient(load(branchedLines()))
        shown({
            ThreadDetailScreen(threadId = rawThread, coreClient = client, onNavigateBack = null, draftStore = drafts, threadRef = GoatThreadRef(env, rawThread))
        }) {
            assertTrue(hasPart("Use Kotlin"))
            assertFalse("The version that was replaced is hidden", hasPart("Use Java"))
            press("Message actions")
            assertTrue(has("Quote reply"))
            assertFalse(has("Edit message"))
            hostStatus(env, branching)
            assertTrue("The open menu follows the status", has("Edit message"))
            press("Edit message")
            assertEquals("Build it", typed())
            press("Cancel")
            press("Message actions", first = true)
            press("Switch branch")
            assertTrue(has("Version 1"))
            press("Version 1")
            assertEquals(listOf("r2"), client.switches)
            client.thread.value = load(branchedLines() + switched(15, "r1", before = "r3"))
            assertTrue(hasPart("Rewound to an earlier point"))
            press("Return")
            assertEquals(listOf("r2", "r3"), client.switches)
        }
    }

    // ---- Texts ----

    @Test
    fun everyLanguageHasTheSameTexts() {
        val res = generateSequence(File("").absoluteFile) { it.parentFile }.map { File(it, "src/main/res") }.first { it.isDirectory }
        fun texts(folder: String): Map<String, String> {
            val nodes = DocumentBuilderFactory.newInstance().newDocumentBuilder().parse(File(res, "$folder/strings_beta23_branch.xml")).getElementsByTagName("string")
            return (0 until nodes.length).associate { nodes.item(it).attributes.getNamedItem("name").nodeValue to nodes.item(it).textContent }
        }
        val english = texts("values")
        assertTrue(english.keys.all { it.startsWith("b23_branch_") })
        val slots = Regex("%\\d\\$[sd]")
        for (folder in listOf("de", "es", "fr", "ja", "ko", "pt-rBR", "ru", "zh").map { "values-$it" }) {
            val translated = texts(folder)
            assertEquals(folder, english.keys, translated.keys)
            for ((name, text) in translated) {
                assertTrue("$folder $name", text.isNotBlank())
                assertEquals("$folder $name", slots.findAll(english.getValue(name)).map { it.value }.toSet(), slots.findAll(text).map { it.value }.toSet())
            }
        }
    }
}
