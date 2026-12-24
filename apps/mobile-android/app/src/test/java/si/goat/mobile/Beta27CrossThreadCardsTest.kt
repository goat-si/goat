package si.goat.mobile

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.models.BotRunStatus
import si.goat.mobile.core.models.BotSummary
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.threads.ThreadFeedActivity
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadFeedItemKind
import si.goat.mobile.features.threads.ThreadFeedLifecycle
import si.goat.mobile.features.threads.ThreadFeedMessage
import si.goat.mobile.features.threads.ThreadFeedSource
import si.goat.mobile.features.threads.ThreadFeedSourceEntry
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.detail.CrossThreadBots
import si.goat.mobile.features.threads.detail.ThreadFeedDisclosure
import si.goat.mobile.features.threads.detail.ThreadFeedPresenter
import si.goat.mobile.features.threads.detail.ThreadFeedRow
import si.goat.mobile.features.threads.detail.CrossThreadFeed
import si.goat.mobile.features.threads.detail.TurnThreadCardTarget
import si.goat.mobile.features.threads.detail.TurnThreadCardVia
import si.goat.mobile.features.threads.detail.crossThreadPreview
import si.goat.mobile.features.threads.detail.CrossThreadCall
import si.goat.mobile.features.threads.detail.resolveTurnThreadCardPresentation

/** Cards for messages between threads: who was written to, what was said, and a title when the phone holds no card. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta27CrossThreadCardsTest {
    private fun call(output: String, input: String = "{}", tool: String = "thread.send", omitted: Boolean = false, run: String? = "r1") =
        CrossThreadCall.read(
            JSONObject().put("toolName", tool).put("status", "completed").put("input", JSONObject(input)).put("outputOmitted", omitted)
                .put(if (omitted) "outputMeta" else "output", JSONObject(output)),
            "dynamic_tool", run,
        )

    private fun launch(output: String, title: String, run: String? = "r1") =
        call(output, JSONObject().put("title", title).toString(), tool = "thread.launch", run = run)

    private fun send(output: String, input: String = "{}", tool: String = "thread.send", omitted: Boolean = false) =
        call(output, input, tool, omitted)?.targets.orEmpty()

    // The same cases as crates/goat2-client-core/src/composer_subagent/gap_tests.rs "Bot cross-thread cards".

    @Test
    fun aSendNamesTheBotAndItsPreviewFromTheRowOrTheResult() {
        val row = """{"threadId":"thr_b","messageId":"in_1","threads":[{"threadId":"thr_b","messageId":"in_1","title":"GOAT","threadKind":"bot","botId":"bot_1","botName":"GOAT","messagePreview":"Ship it"}]}"""
        val result = """{"status":"ok","value":{"threadId":"thr_b","inputId":"in_1","title":"GOAT","targetKind":"bot","targetBotId":"bot_1","targetBotName":"GOAT","messagePreview":"Ship it"}}"""
        for ((output, omitted) in listOf(row to true, result to false)) {
            val card = send(output, """{"path":"thread.send"}""", tool = "goat_call", omitted = omitted).single()
            assertEquals(TurnThreadCardVia.SEND, card.via)
            assertEquals("bot_1", card.targetBotId)
            assertEquals("GOAT", card.targetBotName)
            assertTrue(card.targetIsBot)
            assertEquals("Ship it", card.messagePreview)
            assertEquals("The title the computer recorded counts as one of the feed", "GOAT", card.title)
        }
    }

    @Test
    fun aThreadABotOnlyStartedIsNotABot() {
        val card = send("""{"threadId":"thr_w","threads":[{"threadId":"thr_w","threadKind":"worker","botId":"bot_1","botName":"GOAT"}]}""").single()
        assertFalse(card.targetIsBot)
        assertNull(card.targetBotId)
        assertNull(card.targetBotName)
    }

    @Test
    fun aPreviewComesFromTheComputerFirstAndThenFromTheCall() {
        fun preview(input: String, output: String) = send(output, input).single().messagePreview
        val older = """{"threadId":"a"}"""
        assertEquals("one two", preview("""{"text":"one\n two"}""", older))
        assertEquals("alias", preview("""{"message":"alias"}""", older))
        assertNull(preview("{}", older))
        assertEquals("key [REDACTED]", preview("""{"text":"key hunter2"}""", """{"threadId":"a","messagePreview":"key [REDACTED]"}"""))
        val cut = preview(JSONObject().put("text", "한글🐐 ".repeat(200)).toString(), older)!!
        assertTrue(cut.codePointCount(0, cut.length) <= 160)
        assertTrue(cut.endsWith("…"))
        assertNull(send(older, """{"text":"brief"}""", tool = "thread.launch").single().messagePreview)
    }

    @Test
    fun twoSendsToOneThreadAreOneCardWithTheLaterText() {
        fun item(id: String, text: String) = activity(id, call("""{"threadId":"a","messagePreview":"$text"}"""))
        val cards = CrossThreadFeed.of(listOf(item("1", "first"), item("2", "second"))).targetsByRun.getValue("r1")
        assertEquals("second", cards.single().messagePreview)
    }

    // ---- Titles from the same feed ----

    @Test
    fun aSendToAThreadThisFeedStartedShowsThatThreadsTitle() {
        val rows = rows(
            activity("launch", launch("""{"threadId":"thr_lane","host":"cc-04","peerNodeId":"node-cc"}""", "Android lane 3B", run = "r0")),
            activity("send", call("""{"threadId":"thr_lane","host":"cc-04","peerNodeId":"node-cc"}""", """{"text":"Merge the base first"}""")),
        )
        val card = cardsOf(rows, "r1").single()
        assertEquals("Android lane 3B", card.title)

        val shown = resolveTurnThreadCardPresentation(card, workspace(), emptyMap(), "env-hub")
        assertEquals("Android lane 3B", shown.title)
        assertTrue(shown.isTitleKnown)
        assertEquals("Merge the base first", shown.messagePreview)
    }

    @Test
    fun workerReportsAndMessageHeadersNameThreadsToo() {
        val report = system("m1", "[child thread thr_kid \"Fix the login\" finished: completed]\n\nDone.")
        val header = system("m2", "[GOAT: the agent in GOAT thread \"thr_peer\" sent this message, not the user.]\n\n[Release desk → Android] Cut it", sender = "thr_peer")
        val index = CrossThreadFeed.of(listOf(report, header))
        assertEquals("Fix the login", index.titleOf("thr_kid"))
        assertEquals("Fix the login", index.titleOf("env-hub::thr_kid"))
        assertEquals("Release desk", index.titleOf("thr_peer"))
        assertNull(index.titleOf("thr_other"))
    }

    @Test
    fun theLatestTitleWinsAndAnotherComputersThreadKeepsItsOwn() {
        val index = CrossThreadFeed.of(
            listOf(
                activity("1", launch("""{"threadId":"thr_a","peerNodeId":"n1"}""", "Old name")),
                activity("2", call("""{"threadId":"thr_a","peerNodeId":"n1","title":"New name"}""")),
                activity("3", launch("""{"threadId":"thr_a","peerNodeId":"n2"}""", "Other machine")),
            ),
        )
        assertEquals("New name", index.titleOf("thr_a", nodeId = "n1"))
        assertEquals("Other machine", index.titleOf("thr_a", nodeId = "n2"))
        assertNull(index.titleOf("thr_a", nodeId = "n3"))
        assertNull("On two computers, and nobody says which", index.titleOf("thr_a"))
    }

    @Test
    fun aFeedThatSaysNothingNewIsNotReadAgain() {
        val send = activity("1", call("""{"threadId":"thr_a"}"""))
        val answer = ThreadFeedSourceEntry.Message(ThreadFeedMessage(ThreadFeedItem("a", ThreadMessageKind.ASSISTANT, "GOAT", "Do", ""), runId = "r1", createdAt = 3L))
        val before = CrossThreadFeed.of(listOf(send, answer))
        val streamed = answer.copy(message = answer.message.copy(item = answer.message.item.copy(body = "Done")))
        assertSame(before, CrossThreadFeed.of(listOf(send, streamed)))
        assertEquals("Lane", CrossThreadFeed.of(listOf(send, activity("2", launch("""{"threadId":"thr_a"}""", "Lane")))).titleOf("thr_a"))
    }

    @Test
    fun aPersonsPastedReportNamesNothingAndOtherToolsReachNoThread() {
        val pasted = ThreadFeedItem("u", ThreadMessageKind.USER, "You", "[child thread thr_kid \"Fake\" finished: completed]", "")
        assertNull(CrossThreadFeed.of(listOf(ThreadFeedSourceEntry.Message(ThreadFeedMessage(pasted, runId = null, createdAt = 1L)))).titleOf("thr_kid"))
        assertNull(call("""{"threadId":"t"}""", tool = "goat_thread_read"))
        assertNull(call("""{"threadId":"t"}""", tool = "mcp__other__thread_send"))
        assertNull(call("""{"threadId":"t"}""", tool = "web_search"))
        assertNull(call("""{"threadId":"t"}""", """{"path":"memory.search"}""", tool = "goat_call"))
        assertEquals("t", call("""{"threadId":"t"}""", """{"resource":"thread","verb":"send"}""", tool = "goat_call")?.targets?.single()?.threadId)
    }

    @Test
    fun aThreadNobodyNamesStillShowsWhatWasSent() {
        val card = send("""{"threadId":"thr_x","host":"MacBook"}""", """{"text":"Check the build"}""").single()
        val shown = resolveTurnThreadCardPresentation(card, workspace(), emptyMap(), "env-hub")
        assertFalse(shown.isTitleKnown)
        assertEquals("Check the build", shown.messagePreview)
        assertNull(shown.bot)
    }

    @Test
    fun aHeldCardsTitleStillComesFirst() {
        val target = TurnThreadCardTarget("thr_live", via = TurnThreadCardVia.SEND, title = "Feed title")
        val live = ThreadSummary("env-hub::thr_live", "Live title", "", "", "", environmentId = "env-hub")
        assertEquals("Live title", resolveTurnThreadCardPresentation(target, workspace(listOf(live)), emptyMap(), "env-hub").title)
    }

    @Test
    fun aReceivedMessageGetsItsSendersTitleFromTheFeed() {
        val rows = rows(
            activity("launch", launch("""{"threadId":"thr_lane"}""", "Android lane 3B", run = "r0")),
            system("m1", "[GOAT: the agent in GOAT thread \"thr_lane\" sent this message, not the user.]\n\nDone", sender = "thr_lane"),
        )
        val message = rows.filterIsInstance<ThreadFeedRow.Message>().single()
        assertEquals(mapOf("thr_lane" to "Android lane 3B"), message.sourceTitles)
    }

    // ---- Bot or thread ----

    @Test
    fun aSendToABotsChatIsThatBotAndAWorkerIsNot() {
        val toBot = resolveTurnThreadCardPresentation(TurnThreadCardTarget("thr_goat", via = TurnThreadCardVia.SEND), workspace(), emptyMap(), "env-hub")
        assertEquals("main", toBot.bot?.botId)
        assertEquals("GOAT", toBot.bot?.name)
        assertEquals("bean", toBot.bot?.entry?.avatar)
        val worker = ThreadSummary("env-hub::thr_w", "Worker", "", "", "", environmentId = "env-hub", botId = "main")
        assertNull(resolveTurnThreadCardPresentation(TurnThreadCardTarget("thr_w"), workspace(listOf(worker)), emptyMap(), "env-hub").bot)
        // The computer's record stands in for a bot this phone does not hold.
        val away = TurnThreadCardTarget("thr_far", via = TurnThreadCardVia.SEND, targetBotId = "bot_9", targetBotName = "Ops", targetIsBot = true)
        assertEquals("Ops", resolveTurnThreadCardPresentation(away, workspace(), emptyMap(), "env-hub").bot?.name)
    }

    @Test
    fun aBotIsFoundByItsSessionOrItsCardAndOnlyOnItsOwnComputer() {
        fun of(id: String, machine: String? = null, meta: Map<String, ThreadListItemMetadata> = emptyMap(), threads: List<ThreadSummary> = emptyList()) =
            CrossThreadBots.ofThread(id, machine, workspace(threads), meta, "env-hub")?.botId
        assertEquals("main", of("thr_goat"))
        assertEquals("main", of("env-hub::thr_goat"))
        assertNull("Another computer's thread is no bot of this one", of("env-far::thr_goat"))
        assertNull("A computer this phone does not know is not this one", of("thr_goat", machine = "Unknown Mac"))
        val tab = ThreadSummary("env-hub::thr_tab", "Tab", "", "", "", environmentId = "env-hub", botId = "ops")
        val own = mapOf("env-hub::thr_tab" to ThreadListItemMetadata("env-hub::thr_tab", "env-hub", isBotSession = true))
        assertEquals("ops", of("thr_tab", meta = own, threads = listOf(tab)))
        assertNull(of("thr_tab", threads = listOf(tab)))
    }

    @Test
    fun aPreviewIsOnePlainLineWithoutTheSenderNote() {
        assertEquals("배포 확인해줘", crossThreadPreview("[GOAT: the agent in GOAT thread \"thr_1\" sent this message, not the user.]\n\n## 배포 확인해줘\n자세한 내용"))
        assertEquals("Go", crossThreadPreview("<goat_skill name=\"x\">\nlong\n</goat_skill>\n\n**Go**"))
        assertEquals("", crossThreadPreview("[GOAT: the agent in GOAT thread \"thr_1\" sent this message, not the user.]"))
        val long = crossThreadPreview("가".repeat(300))
        assertEquals(140, long.codePointCount(0, long.length))
        assertTrue(long.endsWith("…"))
    }

    // ---- Fixtures ----

    private fun activity(id: String, call: CrossThreadCall?) = ThreadFeedSourceEntry.Activity(
        ThreadFeedActivity(id, 1L, call!!.item.runId, kind = ThreadFeedItemKind.DYNAMIC_TOOL, lifecycle = ThreadFeedLifecycle.COMPLETED, label = "Call", crossThreadCall = call),
    )

    private fun system(id: String, text: String, sender: String? = null) = ThreadFeedSourceEntry.Message(
        ThreadFeedMessage(
            ThreadFeedItem(id, ThreadMessageKind.SYSTEM, "System", text, "", isInternalDelivery = true, deliverySenderThreadId = sender, recordedSenderThreadId = sender),
            runId = null, createdAt = 2L,
        ),
    )

    private fun rows(vararg entries: ThreadFeedSourceEntry) = ThreadFeedPresenter.rows(ThreadFeedSource(entries.toList()), ThreadFeedDisclosure())

    private fun cardsOf(rows: List<ThreadFeedRow>, run: String) = rows.filterIsInstance<ThreadFeedRow.TurnThreadCards>().single { it.runId == run }.targets

    private fun workspace(threads: List<ThreadSummary> = emptyList()) = WorkspaceSnapshot(
        connectionState = CoreConnectionState.Disconnected, activeEnvironmentName = null, accountInitial = "J", needsYouCount = 0,
        bots = listOf(bot("main", "GOAT", "thr_goat", isMain = true), bot("ops", "Ops", "thr_ops")),
        threads = threads, inboxItems = emptyList(), librarySections = emptyList(),
    )

    private fun bot(id: String, name: String, session: String, isMain: Boolean = false) = BotSummary(
        id, name, "Hub", BotRunStatus.IDLE, "", 0, rosterEnvironmentId = "env-hub", sessionThreadId = session, isMain = isMain, avatar = "bean",
    )
}
