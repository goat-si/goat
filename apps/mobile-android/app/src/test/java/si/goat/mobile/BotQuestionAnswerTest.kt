package si.goat.mobile

import androidx.compose.runtime.CompositionLocalProvider
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.runBlocking
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.app.CutoverMigrationState
import si.goat.mobile.core.rpc.CutoverGatedGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.bots.chat.GoatBotChatScreen
import si.goat.mobile.features.bots.chat.GoatBotEntry
import si.goat.mobile.features.bots.chat.GoatBotFullViewModel
import si.goat.mobile.features.bots.chat.GoatBotViewModelHolder
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.LocalGoatNavigator

/** A question on the card of the bot chat, with the real client: what goes to the computer, and what the card shows after it. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [34], qualifiers = "en-w411dp-h891dp-xhdpi", application = android.app.Application::class)
class BotQuestionAnswerTest {
    private val bridge = FakeNativeClientBridge()
    private val page = JSONArray()
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private lateinit var viewModel: GoatBotFullViewModel

    @After fun tearDown() = scope.cancel()

    private val send get() = RuntimeEnvironment.getApplication().getString(R.string.b34_question_send_own)
    private val submitForm get() = RuntimeEnvironment.getApplication().getString(R.string.b23t_input_submit)

    private fun line(seq: Int, type: String) = JSONObject().put("v", 1).put("seq", seq).put("at", "2026-12-22T00:%02d:00Z".format(seq)).put("type", type)
    private fun option(label: String, value: String? = null) = JSONObject().put("label", label).put("description", label).apply { if (value != null) put("value", value) }
    private fun question(id: String, text: String, vararg options: JSONObject) =
        JSONObject().put("id", id).put("header", "").put("question", text).put("options", JSONArray(options.toList()))
    private fun asks(id: String, vararg questions: JSONObject) {
        page.put(
            line(3, "request.opened").put("requestId", id).put("kind", "question").put("runId", "run-1")
                .put("summary", questions.first().getString("question")).put("questions", JSONArray(questions.toList())),
        )
    }
    private fun resolved(id: String, change: JSONObject.() -> Unit) = emit(
        JSONObject().put("type", "thread_event_batch").put("threadId", "thr-bot")
            .put("lines", JSONArray().put(line(4, "request.resolved").put("requestId", id).apply(change))),
    )
    private fun emit(frame: JSONObject) = bridge.emitInboundFrame("env-1", "sock-1", frame.toString())
    private fun answers() = bridge.sentRpcs.filter { it.method == "resolve_request" }.map { JSONObject(it.paramsJson) }

    private fun chat(verify: Beta25TestScreen.() -> Unit) {
        bridge.rpcResponder = { rpc -> true to if (rpc.method == "read_page") JSONObject().put("lines", page).put("hasMore", false).toString() else "{}" }
        val live = LiveGoatCoreClient(PenChannel.DEV, bridge, ioDispatcher = Dispatchers.Main.immediate)
        val client = CutoverGatedGoatCoreClient(
            penChannel = PenChannel.DEV, cutoverState = MutableStateFlow<CutoverMigrationState>(CutoverMigrationState.NoLegacyData),
            underlyingProvider = { live }, scope = scope, ioDispatcher = Dispatchers.Main.immediate,
        )
        emit(JSONObject().put("type", "phone_hello").put("environmentId", "env-1"))
        emit(
            JSONObject().put("type", "bot_changed").put("subId", "cards-1")
                .put("bot", JSONObject().put("botId", "goat").put("role", "main").put("name", "GOAT Bot").put("sessionThreadId", "thr-bot")),
        )
        emit(JSONObject().put("type", "cards_caught_up").put("subId", "cards-1"))
        emit(JSONObject().put("type", "host_status").put("contractsVersion", 2))
        viewModel = GoatBotViewModelHolder().forBot(client, "goat", "env-1")
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry(), onUnregisteredRoute = {})
        val screen = Beta25TestScreen {
            GoatNativeTheme {
                CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                    GoatBotChatScreen(viewModel = viewModel, onBack = {}, onOpenArtifact = null, canOpenThread = { _, _ -> true }, onOpenThread = { _, _ -> })
                }
            }
        }
        try { screen.verify() } finally { screen.close() }
    }

    @Test
    fun anOptionIsAnsweredWithItsValueAndShownWithItsLabel() {
        asks("value", question("track", "Which track?", option("Beta", "b"), option("Production", "prod")))
        chat {
            assertTrue(settleUntil { has("Production") })
            click("Production")
            click(send)
            val sent = answers().single()
            assertEquals("prod", sent.getJSONObject("answers").get("track"))
            assertEquals("value", sent.getString("requestId"))
            assertTrue("${texts()}", "Production" in texts() && "prod" !in texts())
            resolved("value") { put("outcome", "answered").put("answers", JSONObject().put("track", "prod")) }
            settle()
            assertTrue("${texts()}", "Production" in texts() && "prod" !in texts() && "Beta" !in texts())
        }
    }

    @Test
    fun anOptionWithoutAValueIsAnsweredWithItsLabel() {
        asks("label", question("track", "Which track?", option("Beta"), option("Nightly")))
        chat {
            assertTrue(settleUntil { has("Nightly") })
            click("Nightly")
            click(send)
            assertEquals("Nightly", answers().single().getJSONObject("answers").get("track"))
        }
    }

    private fun decides(id: String) {
        page.put(
            line(3, "request.opened").put("requestId", id).put("kind", "decision").put("summary", "Ship it?")
                .put("options", JSONArray().put(JSONObject().put("id", "ship").put("label", "Ship now")).put(JSONObject().put("id", "wait").put("label", "Wait a day"))),
        )
    }

    /** The computer refuses a decision that comes with "answers". */
    @Test
    fun aDecisionIsAnsweredWithItsOption() {
        decides("decision")
        chat {
            assertTrue("${texts()}", settleUntil { has("Wait a day") })
            click("Wait a day")
            click(send)
            val sent = answers().single()
            assertEquals("decided", sent.getString("outcome"))
            assertEquals("wait", sent.optString("optionId"))
            assertFalse(sent.has("answers") || sent.has("text"))
            assertTrue("${texts()}", "Wait a day" in texts() && "wait" !in texts())
        }
    }

    @Test
    fun aDecisionTakesWordsOfOnesOwn() {
        decides("words")
        chat {
            assertTrue("${texts()}", settleUntil { has("Wait a day") })
            click("Something else")
            type("On Monday", "Type your own answer")
            click(send)
            val sent = answers().single()
            assertEquals("answered", sent.getString("outcome"))
            assertEquals("On Monday", sent.getString("text"))
            assertFalse(sent.has("answers") || sent.has("optionId"))
        }
    }

    /** Two options may read the same. The value then says which one it was. */
    @Test
    fun anAnswerFromHereHasTheLetterOfItsOption() {
        asks("here", question("track", "Which track?", option("Same", "a"), option("Same", "b"), option("Other", "c")))
        chat {
            assertTrue(settleUntil { has("Other") })
            click("B. Same")
            click(send)
            assertEquals("b", answers().single().getJSONObject("answers").get("track"))
            assertAnswer("B", "Same")
            resolved("here") { put("outcome", "answered").put("answers", JSONObject().put("track", "b")) }
            settle()
            assertAnswer("B", "Same")
        }
    }

    @Test
    fun anAnswerFromElsewhereHasTheLetterOfItsOption() {
        val options = arrayOf(option("Same", "a"), option("Same", "b"), option("a", "c"), option("Plain"))
        // The value comes before a label that reads the same, and words are an answer of one's own only when nothing fits.
        for ((answer, letter, shown) in listOf(Triple("b", "B", "Same"), Triple("a", "A", "Same"), Triple("Plain", "D", "Plain"), Triple("Canary", "E", "Canary"))) {
            while (page.length() > 0) page.remove(0)
            asks("elsewhere-$answer", question("track", "Which track?", *options))
            chat {
                assertTrue(settleUntil { has("Plain") })
                resolved("elsewhere-$answer") { put("outcome", "answered").put("answers", JSONObject().put("track", answer)) }
                settle()
                assertAnswer(letter, shown)
            }
        }
    }

    @Test
    fun severalChoicesFromElsewhereAreNoAnswerOfOnesOwn() {
        asks("several", question("track", "Which track?", option("Beta", "b"), option("Production", "prod")).put("multiSelect", true))
        chat {
            assertTrue(settleUntil { has("Beta") })
            resolved("several") { put("outcome", "answered").put("answers", JSONObject().put("track", JSONArray(listOf("b", "prod")))) }
            settle()
            assertAnswer(null, "Beta, Production")
        }
    }

    @Test
    fun aQuestionClosedByTheComputerWithATextIsNoAnswer() {
        asks("ended", question("track", "Which track?", option("Beta")))
        chat {
            assertTrue(settleUntil { has("Beta") })
            resolved("ended") { put("outcome", "cancel").put("text", "the run ended") }
            assertTrue("${texts()}", settleUntil { has("Question closed") })
            assertFalse(has("the run ended"))
            assertFalse(has("You answered: the run ended"))
        }
    }

    @Test
    fun ownWordsAreOfferedOnlyWhenTheyAreAllowed() {
        asks("closed-list", question("track", "Which track?", option("Beta")).put("allowCustomAnswer", false))
        chat {
            assertTrue(settleUntil { has("Beta") })
            assertFalse("${texts()}", has("Something else"))
        }
    }

    @Test
    fun aQuestionNobodyWaitsForAnymoreCannotBeAnswered() {
        page.put(
            line(3, "request.opened").put("requestId", "stopped").put("kind", "question").put("summary", "Which track?").put("responseCapability", "not_resumable")
                .put("questions", JSONArray().put(question("track", "Which track?", option("Beta")))),
        )
        chat {
            assertTrue(settleUntil { has("Beta") })
            assertFalse(isEnabled("Beta"))
            assertFalse(isEnabled(send))
            assertTrue("${texts()}", has(RuntimeEnvironment.getApplication().getString(R.string.b23t_input_process_gone)))
        }
    }

    @Test
    fun anEmptyValueStaysAValue() {
        asks("empty", question("note", "Which note?", option("Submit empty value", ""), option("Beta", "b")))
        chat {
            assertTrue(settleUntil { has("Submit empty value") })
            click("Submit empty value")
            click(send)
            assertEquals("", answers().single().getJSONObject("answers").get("note"))
            assertAnswer("A", "Submit empty value")
            resolved("empty") { put("outcome", "answered").put("answers", JSONObject().put("note", "")) }
            settle()
            assertAnswer("A", "Submit empty value")
        }
    }

    @Test
    fun aQuestionWithoutOptionsTakesWords() {
        asks("open", question("name", "What is its name?"))
        chat {
            assertTrue("${texts()}", settleUntil { has(submitForm) })
            type("Canary", RuntimeEnvironment.getApplication().getString(R.string.b23t_input_custom))
            click(submitForm)
            assertEquals("Canary", answers().single().getJSONObject("answers").get("name"))
            assertAnswer(null, "Canary")
        }
    }

    @Test
    fun aQuestionThatTakesSeveralIsAnsweredWithAList() {
        asks("many", question("tracks", "Which tracks?", option("Beta", "b"), option("Production", "prod")).put("multiSelect", true))
        chat {
            assertTrue(settleUntil { has("Production") })
            click("Production")
            click(if (has(submitForm)) submitForm else send)
            assertEquals("[\"prod\"]", answers().single().getJSONObject("answers").get("tracks").toString())
        }
    }

    private fun live(vararg lines: JSONObject) = emit(
        JSONObject().put("type", "thread_event_batch").put("threadId", "thr-bot").put("lines", JSONArray(lines.toList())),
    )
    private fun liveItem(itemId: String, vararg questions: JSONObject) = JSONObject().put("id", itemId).put("requestId", "codex:3:$itemId").put("type", "user_input_request").put("questions", JSONArray(questions.toList()))
    private fun liveRequest(seq: Int, requestId: String, itemId: String, run: String, vararg questions: JSONObject) =
        line(seq, "request.opened").put("requestId", requestId).put("itemId", itemId).put("kind", "question").put("runId", run)
            .put("summary", "Which track?").put("restartQuestions", JSONArray(questions.toList()))

    /** While the chat is open, the item of a question can come before its request or after it. It names the request as the engine does. */
    @Test
    fun aQuestionThatComesInTwoPartsIsOneQuestion() {
        val question = question("track", "Which track?", option("Beta", "b"), option("Nightly", "n")).put("allowCustomAnswer", false)
        for (isItemFirst in listOf(true, false)) chat {
            val item = JSONObject().put("type", "item_started").put("threadId", "thr-bot").put("runId", "run-1").put("item", liveItem("item-1", question))
            if (isItemFirst) emit(item)
            settle()
            live(liveRequest(5, "req-1", "item-1", "run-1", question))
            if (!isItemFirst) emit(item)
            assertTrue("${texts()}", settleUntil { has("Nightly") })
            assertEquals("${texts()}", 1, texts().count { it == "Nightly" })
            assertEquals("${texts()}", 1, texts().count { it == send || it == submitForm })
            assertFalse("${texts()}", has("Something else"))
            click("Nightly")
            click(send)
            assertEquals("req-1", answers().last().getString("requestId"))
            assertEquals("n", answers().last().getJSONObject("answers").get("track"))
        }
    }

    /** Engines count their items anew in every turn. */
    @Test
    fun theSameItemInALaterTurnIsAnotherQuestion() = chat {
        live(liveRequest(5, "req-1", "item-1", "run-1", question("track", "Which track?", option("Beta"))))
        resolvedAt(6, "req-1") { put("outcome", "answered").put("answers", JSONObject().put("track", "Beta")) }
        live(liveRequest(7, "req-2", "item-1", "run-2", question("region", "Which region?", option("Europe"))))
        assertTrue("${texts()}", settleUntil { has("Europe") })
        assertTrue("${texts()}", has("Beta"))
        assertTrue(has(send))
    }

    private fun resolvedAt(seq: Int, id: String, change: JSONObject.() -> Unit) = live(line(seq, "request.resolved").put("requestId", id).apply(change))

    /** The log can have the answer before the reply comes, and the reply can come too late. */
    @Test
    fun anAnswerThatIsInTheLogDidNotFail() {
        asks("late", question("track", "Which track?", option("Beta", "b")))
        chat {
            assertTrue(settleUntil { has("Beta") })
            click("Beta")
            var isAnswered = true
            bridge.rpcResponder = { rpc ->
                if (rpc.method == "resolve_request" && isAnswered) resolved("late") { put("outcome", "answered").put("answers", JSONObject().put("track", "b")) }
                if (rpc.method == "resolve_request") throw IllegalStateException("no reply") else true to "{}"
            }
            click(send)
            settle()
            isAnswered = false
            assertEquals("${viewModel.uiState.value.actionErrorMessage}", null, viewModel.uiState.value.actionErrorMessage)
            assertAnswer("A", "Beta")
        }
    }

    private fun Beta25TestScreen.assertAnswer(letter: String?, text: String) {
        val shown = texts()
        assertEquals("$shown", listOfNotNull(letter), shown.filter { it.length == 1 && it[0] in 'A'..'E' })
        assertTrue("$shown", text in shown)
        assertFalse("$shown", has(send))
    }

    @Test
    fun aQuestionThatIsNotFoundIsNotAnswered() {
        asks("found", question("track", "Which track?", option("Beta")))
        chat {
            assertTrue(settleUntil { has("Beta") })
            runBlocking {
                assertTrue(viewModel.service.answerQuestion("gone", 0) is M4CResult.Failure)
                assertTrue(viewModel.service.answerQuestion("found", 7) is M4CResult.Failure)
                assertTrue(viewModel.service.answerQuestionFreeform("gone", "Canary") is M4CResult.Failure)
            }
            assertEquals("a row number is no answer", emptyList<String>(), answers().map { it.toString() })
        }
    }

    /** The id of an item is not the id of a request, and the computer would file the answer nowhere. */
    @Test
    fun nothingIsSentWhileOnlyTheItemIsHere() = chat {
        emit(JSONObject().put("type", "item_started").put("threadId", "thr-bot").put("runId", "run-1").put("item", liveItem("item-1", question("track", "Which track?", option("Beta", "b")))))
        assertTrue("${texts()}", settleUntil { has("Beta") })
        val shown = viewModel.uiState.value.snapshot!!.entries.filterIsInstance<GoatBotEntry.Bot>().single { it.isQuestion }.id
        runBlocking {
            assertTrue(viewModel.service.answerQuestion(shown, 0) is M4CResult.Failure)
            assertTrue(viewModel.service.answerQuestionFreeform(shown, "Canary") is M4CResult.Failure)
        }
        assertEquals(emptyList<String>(), answers().map { it.toString() })
    }

    @Test
    fun aFormWithTwoQuestionsIsAnsweredAsAWhole() {
        asks(
            "form", question("track", "Which track?", option("Beta", "b"), option("Production", "prod")),
            question("region", "Which region?", option("Europe", "eu"), option("Asia", "as")),
        )
        chat {
            assertTrue("${texts()}", settleUntil { has("Europe") })
            click("Production")
            assertFalse("one answer is missing", isEnabled(submitForm))
            click("Europe")
            click(submitForm)
            val sent = answers().single().getJSONObject("answers")
            assertEquals("prod", sent.get("track"))
            assertEquals("eu", sent.get("region"))
            settle()
            assertFalse("${texts()}", has(submitForm))
            assertTrue("${texts()}", has("Production, Europe"))
        }
    }

    @Test
    fun anAnsweredQuestionStaysClosedUntilTheLogSaysSo() {
        asks("closed", question("track", "Which track?", option("Beta"), option("Nightly")))
        chat {
            assertTrue(settleUntil { has("Nightly") })
            click("Nightly")
            click(send)
            assertFalse("no second answer can be sent", has(send))
            assertTrue("Nightly" in texts())
            assertFalse("${texts()}", "Beta" in texts())
            // The log never heard of the answer.
            viewModel.pullRefresh()
            assertTrue("a fresh load shows what the log has", settleUntil { has("Beta") })
        }
    }

    @Test
    fun anAnswerOfOnesOwnClosesTheQuestionToo() {
        asks("own", question("track", "Which track?", option("Beta")))
        chat {
            assertTrue(settleUntil { has("Beta") })
            click("Something else")
            type("Canary", "Type your own answer")
            click(send)
            assertEquals("Canary", answers().single().getJSONObject("answers").get("track"))
            assertFalse(has(send))
            assertTrue("Canary" in texts())
        }
    }

    @Test
    fun aWithdrawnQuestionIsNoAnswer() {
        asks("withdrawn", question("track", "Which track?", option("Beta")))
        chat {
            assertTrue(settleUntil { has("Beta") })
            resolved("withdrawn") { put("outcome", "withdrawn") }
            assertTrue("${texts()}", settleUntil { has("Withdrawn") })
            assertFalse(has("Dismissed"))
            assertFalse(has("You answered: Dismissed"))
            assertFalse(has(send))
        }
    }

    private fun closesWhileOpen(word: String, outcome: String) {
        asks("open-$outcome", question("track", "Which track?", option("Beta")))
        chat {
            assertTrue(settleUntil { has("Beta") })
            resolved("open-$outcome") { put("outcome", outcome) }
            assertTrue("${texts()}", settleUntil { has(word) })
            assertFalse(has(send) || has(submitForm) || has("You answered: $word"))
        }
    }

    @Test fun anOpenQuestionExpires() = closesWhileOpen("Expired", "expired")
    @Test fun anOpenQuestionIsDismissedOnAnotherDevice() = closesWhileOpen("Dismissed", "cancel")
    @Test fun anOpenQuestionEndsInAWayThisAppDoesNotKnow() = closesWhileOpen("Question closed", "superseded")

    private fun asksInSummary(id: String) {
        page.put(line(3, "request.opened").put("requestId", id).put("kind", "question").put("origin", "agent").put("summary", "What should it be called?"))
    }

    /** An agent can ask with a summary and no question. The computer then reads the text, and an older one between them lets the text pass only with "answers". */
    @Test
    fun aSummaryWithoutAQuestionIsAnsweredWithWords() {
        asksInSummary("sum")
        chat {
            assertTrue("${texts()}", settleUntil { has(submitForm) })
            type("Canary", RuntimeEnvironment.getApplication().getString(R.string.b23t_input_custom))
            click(submitForm)
            val sent = answers().single()
            assertEquals("answered", sent.getString("outcome"))
            assertEquals("Canary", sent.optString("text"))
            assertEquals("""{"sum":"Canary"}""", sent.optJSONObject("answers")?.toString())
            assertAnswer(null, "Canary")
        }
    }

    /** The log has the answer of another device, and the reply to mine never comes. */
    @Test
    fun anAnswerFromElsewhereIsNotCoveredByMine() {
        asks("race", question("track", "Which track?", option("Beta", "b"), option("Nightly", "n")))
        chat {
            assertTrue(settleUntil { has("Nightly") })
            click("Beta")
            bridge.rpcResponder = { rpc ->
                if (rpc.method == "resolve_request") {
                    resolved("race") { put("outcome", "answered").put("answers", JSONObject().put("track", "n")) }
                    throw IllegalStateException("no reply")
                } else true to "{}"
            }
            click(send)
            settle()
            assertAnswer("B", "Nightly")
            assertEquals("This question was already answered.", viewModel.uiState.value.actionErrorMessage)
        }
    }

    private fun itemStarted(itemId: String, run: String?, vararg questions: JSONObject) =
        emit(JSONObject().put("type", "item_started").put("threadId", "thr-bot").putOpt("runId", run).put("item", liveItem(itemId, *questions)))
    private fun openAsks() = viewModel.uiState.value.snapshot!!.entries.filterIsInstance<GoatBotEntry.Bot>().filter { it.isQuestionOpen }.map { it.askId to it.options }

    /** Until the request is here nobody can take an answer. What was chosen meanwhile stays. */
    @Test
    fun aChoiceMadeBeforeTheRequestCameStays() = chat {
        itemStarted("item-7", "run-1", question("track", "Which track?", option("Beta", "b"), option("Nightly", "n")))
        assertTrue("${texts()}", settleUntil { has("Nightly") })
        click("Nightly")
        assertFalse("nothing takes the answer yet", isEnabled(send))
        assertFalse(has(RuntimeEnvironment.getApplication().getString(R.string.b23t_input_process_gone)))
        live(line(5, "request.opened").put("requestId", "req-7").put("itemId", "item-7").put("kind", "question").put("runId", "run-1").put("summary", "Which track?"))
        settle()
        assertEquals(listOf("B. Nightly"), chosenLabels())
        assertTrue(isEnabled(send))
        click(send)
        assertEquals("req-7", answers().single().getString("requestId"))
        assertEquals("n", answers().single().getJSONObject("answers").get("track"))
    }

    @Test
    fun aFormFilledInBeforeTheRequestCameStays() = chat {
        val questions = arrayOf(question("track", "Which track?", option("Beta", "b"), option("Nightly", "n")), question("region", "Which region?", option("Europe", "eu"), option("Asia", "as")))
        itemStarted("item-8", "run-1", *questions)
        assertTrue("${texts()}", settleUntil { has("Europe") })
        click("Nightly")
        click("Europe")
        assertFalse(isEnabled(submitForm))
        live(line(5, "request.opened").put("requestId", "req-8").put("itemId", "item-8").put("kind", "question").put("runId", "run-1").put("summary", "Which track?"))
        settle()
        assertTrue(isEnabled(submitForm))
        click(submitForm)
        assertEquals("req-8", answers().single().getString("requestId"))
        assertEquals("n" to "eu", answers().single().getJSONObject("answers").run { get("track") to get("region") })
    }

    @Test
    fun theItemOfAnotherTurnDoesNotJoinAnOpenQuestion() = chat {
        live(liveRequest(5, "req-1", "item-1", "run-1", question("track", "Which track?", option("Beta", "b"))))
        itemStarted("item-1", "run-2", question("region", "Which region?", option("Europe", "eu")))
        assertTrue("${texts()}", settleUntil { has("Europe") })
        assertEquals(listOf("req-1" to listOf("Beta"), "codex:3:item-1" to listOf("Europe")), openAsks())
    }

    /** A wrong target is worse than two cards. */
    @Test
    fun withoutATurnAnotherQuestionDoesNotJoin() = chat {
        live(liveRequest(5, "req-1", "item-1", "run-1", question("track", "Which track?", option("Beta", "b"))).apply { remove("runId") })
        itemStarted("item-1", "run-9", question("region", "Which region?", option("Europe", "eu"), option("Asia", "as")))
        assertTrue("${texts()}", settleUntil { has("Europe") })
        assertEquals(listOf("req-1" to listOf("Beta"), "codex:3:item-1" to listOf("Europe", "Asia")), openAsks())
    }

    @Test
    fun withoutATurnTheSameQuestionJoins() = chat {
        val track = question("track", "Which track?", option("Beta", "b"))
        live(liveRequest(5, "req-1", "item-1", "run-1", track).apply { remove("runId") })
        itemStarted("item-1", "run-9", track)
        settle()
        assertEquals(listOf("req-1" to listOf("Beta")), openAsks())
    }
}
