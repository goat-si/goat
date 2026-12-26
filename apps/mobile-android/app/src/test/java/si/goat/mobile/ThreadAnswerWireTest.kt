package si.goat.mobile

import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatDestinationRegistry
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.foundation.lazy.rememberLazyListState
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.threads.detail.ThreadFeedController
import si.goat.mobile.features.threads.detail.ThreadPendingRequestSlot
import si.goat.mobile.features.richcontent.ProvideRichContent
import si.goat.mobile.features.richcontent.RichContentScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.runBlocking
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowLooper
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.threads.ThreadFeedSourceEntry
import si.goat.mobile.features.settings.SettingsToolCallVisibility
import si.goat.mobile.features.threads.ThreadFeedItemKind
import si.goat.mobile.features.threads.detail.ThreadContentPresentation
import si.goat.mobile.features.threads.detail.ThreadFeedActions
import si.goat.mobile.features.threads.detail.ThreadFeedDisclosure
import si.goat.mobile.features.threads.detail.ThreadFeedList
import si.goat.mobile.features.threads.detail.ThreadFeedPresenter
import si.goat.mobile.features.threads.detail.ThreadFeedSourceResolver
import si.goat.mobile.features.threads.detail.ThreadLogFactsStore
import si.goat.mobile.features.threads.detail.ThreadToolCallVisibility
import si.goat.mobile.features.threads.detail.ThreadWorkActivityRow
import si.goat.mobile.features.threads.detail.ThreadWorkGlyph
import si.goat.mobile.features.threads.openQuestions

/** What an answer of the thread card is on its way to the computer. An engine takes a list only from a question that takes several. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = android.app.Application::class)
class ThreadAnswerWireTest {
    private val thread = "env-1::thr-1"
    private val bridge = FakeNativeClientBridge()
    private val page = JSONArray()

    private fun line(seq: Int, type: String) = JSONObject().put("v", 1).put("seq", seq).put("at", "2026-12-22T00:%02d:00Z".format(seq)).put("type", type)
    private fun options(vararg choices: Pair<String, String?>) = JSONArray(choices.map { (label, value) -> JSONObject().put("label", label).putOpt("value", value) })
    private fun question(id: String, options: JSONArray, many: Boolean = false) =
        JSONObject().put("id", id).put("header", "").put("question", "Which?").put("options", options).put("multiSelect", many)
    private fun asks(vararg questions: JSONObject) {
        page.put(line(3, "request.opened").put("requestId", "ask").put("kind", "question").put("summary", "Which?").put("questions", JSONArray(questions.toList())))
    }
    private fun decides() {
        val options = JSONArray(listOf("ship" to "Ship now", "wait" to "Wait a day").map { (id, label) -> JSONObject().put("id", id).put("label", label) })
        page.put(line(3, "request.opened").put("requestId", "ask").put("kind", "decision").put("summary", "Ship it?").put("options", options))
    }

    private fun client(open: Int = 1): LiveGoatCoreClient {
        bridge.rpcResponder = { rpc -> true to if (rpc.method == "read_page") JSONObject().put("lines", page).put("hasMore", false).toString() else "{}" }
        val client = LiveGoatCoreClient(PenChannel.DEV, bridge, ioDispatcher = Dispatchers.Main.immediate)
        bridge.emitInboundFrame("env-1", "sock-1", JSONObject().put("type", "phone_hello").put("environmentId", "env-1").toString())
        client.observeThread(thread)
        repeat(20) { ShadowLooper.idleMainLooper() }
        assertEquals("the question is loaded", open, client.observeThread(thread).value?.openQuestions()?.size)
        return client
    }

    private fun sent(answers: Map<String, List<String>>, client: LiveGoatCoreClient = client()): JSONObject {
        assertEquals(CoreActionResult.Accepted, runBlocking { client.submitUserInput(thread, "ask", answers) })
        return JSONObject(bridge.sentRpcs.single { it.method == "resolve_request" }.paramsJson)
    }

    @Test
    fun oneChoiceIsAText() {
        asks(question("track", options("Beta" to "b", "Production" to "prod")))
        assertEquals("prod", sent(mapOf("track" to listOf("prod"))).getJSONObject("answers").get("track"))
    }

    @Test
    fun yesAndNoIsAText() {
        asks(question("sure", options("Yes" to "true", "No" to "false")))
        assertEquals("true", sent(mapOf("sure" to listOf("true"))).getJSONObject("answers").get("sure"))
    }

    @Test
    fun aQuestionThatTakesSeveralGetsAListEvenForOne() {
        asks(question("tracks", options("Beta" to "b", "Production" to "prod"), many = true), question("track", options("Beta" to "b")))
        val answers = sent(mapOf("tracks" to listOf("prod"), "track" to listOf("b"))).getJSONObject("answers")
        assertEquals("[\"prod\"]", answers.getJSONArray("tracks").toString())
        assertEquals("b", answers.get("track"))
    }

    @Test
    fun ownWordsAreATextEverywhere() {
        asks(question("tracks", options("Beta" to "b"), many = true), question("track", options("Beta" to "b")))
        val answers = sent(mapOf("tracks" to listOf("Canary"), "track" to listOf("Edge"))).getJSONObject("answers")
        assertEquals("Canary", answers.get("tracks"))
        assertEquals("Edge", answers.get("track"))
    }

    /** The computer refuses a decision that comes with "answers". */
    @Test
    fun aDecisionGoesWithTheIdOfItsOption() {
        decides()
        val client = client()
        val request = client.observeThread(thread).value!!.openQuestions().single().questions.single()
        val choice = request.options.last().let { it.value ?: it.label }
        val sent = sent(mapOf(request.id to listOf(choice)), client)
        assertEquals("decided", sent.getString("outcome"))
        assertEquals("wait", sent.optString("optionId"))
        assertFalse(sent.has("answers") || sent.has("text"))
    }

    @Test
    fun aDecisionGoesWithOwnWords() {
        decides()
        val client = client()
        val sent = sent(mapOf(client.observeThread(thread).value!!.openQuestions().single().questions.single().id to listOf("On Monday")), client)
        assertEquals("answered", sent.getString("outcome"))
        assertEquals("On Monday", sent.optString("text"))
        assertFalse(sent.has("answers") || sent.has("optionId"))
    }

    /** A reply typed into a notification. */
    @Test
    fun aDecisionIsAnsweredFromANotification() {
        decides()
        val client = client()
        assertEquals(CoreActionResult.Accepted, runBlocking { client.answerInlineAsk(thread, "ask", "wait a day", emptyList()) })
        val sent = JSONObject(bridge.sentRpcs.single { it.method == "resolve_request" }.paramsJson)
        assertEquals("decided", sent.getString("outcome"))
        assertEquals("wait", sent.optString("optionId"))
        assertFalse(sent.has("answers"))
    }

    private fun answeredLine(client: LiveGoatCoreClient, change: JSONObject.() -> Unit): String? {
        val line = line(4, "request.resolved").put("requestId", "ask").apply(change)
        bridge.emitInboundFrame("env-1", "sock-1", JSONObject().put("type", "thread_event_batch").put("threadId", "thr-1").put("lines", JSONArray().put(line)).toString())
        repeat(20) { ShadowLooper.idleMainLooper() }
        return ThreadFeedSourceResolver.resolve(client.observeThread(thread).value!!).entries
            .filterIsInstance<ThreadFeedSourceEntry.Activity>().map { it.activity }.singleOrNull { it.label == "Answered questions" }?.questionAnswer
    }

    @Test
    fun theThreadShowsTheLabelOfAnAnswer() {
        asks(question("track", options("Beta" to "b", "Production" to "prod")))
        assertEquals("Production", answeredLine(client()) { put("outcome", "answered").put("answers", JSONObject().put("track", "prod")) })
    }

    /** The words are those of the web (workLabels.answeredQuestions): shown, spoken and copied. */
    @Test
    fun anAnsweredQuestionIsNamedInTheLanguageOfThePhone() {
        asks(question("track", options("Beta" to "b")))
        page.put(line(4, "request.resolved").put("requestId", "ask").put("outcome", "answered").put("answers", JSONObject().put("track", "b")))
        val rows = ThreadFeedPresenter.rows(ThreadFeedSourceResolver.resolve(client(open = 0).observeThread(thread).value!!), ThreadFeedDisclosure())
        val words = mapOf(
            "en" to "Answered questions", "ko" to "질문에 답변함", "ja" to "質問に回答", "zh" to "已回答问题", "fr" to "Réponses envoyées", "de" to "Fragen beantwortet",
            "es" to "Preguntas respondidas", "pt-rBR" to "Perguntas respondidas", "ru" to "Даны ответы на вопросы",
        )
        for ((language, word) in words) {
            RuntimeEnvironment.setQualifiers("+$language")
            val copied = mutableListOf<String>()
            val actions = ThreadFeedActions(
                onToggleRunFold = {}, onToggleWorkGroup = {}, onToggleWorkRow = { _, _ -> }, onCopy = { copied += it }, onRetryLoad = null,
                onRetryPending = {}, onCancelPending = {}, onEditPending = {}, onFork = null, onOpenThread = null, onQuoteReply = { _, _, _ -> },
            )
            val screen = Beta25TestScreen {
                GoatNativeTheme {
                    CompositionLocalProvider(LocalGoatNavigator provides GoatNavigator(GoatNavigationState(), GoatDestinationRegistry(), onUnregisteredRoute = {})) {
                        ThreadFeedList(
                            rows = rows, presentation = ThreadContentPresentation.Ready(), listState = rememberLazyListState(),
                            streamingState = remember { mutableStateOf("") }, actions = actions, hasFloatingChips = false,
                        )
                    }
                }
            }
            try {
                assertTrue("$language: ${screen.texts()}", screen.settleUntil { word in screen.texts() && word in screen.spoken() })
                screen.longClick(word)
                assertEquals(listOf("$word\nWhich?"), copied)
            } finally { screen.close() }
        }
    }

    @Test
    fun aRequestClosedByTheComputerIsNoAnswer() {
        asks(question("track", options("Beta" to "b")))
        assertNull(answeredLine(client()) { put("outcome", "cancel").put("text", "the run ended") })
    }

    /** The line of a closed question, as it is read and spoken. */
    private fun LiveGoatCoreClient.assertLine(line: String) {
        val activity = ThreadFeedSourceResolver.resolve(observeThread(thread).value!!).entries
            .filterIsInstance<ThreadFeedSourceEntry.Activity>().map { it.activity }.singleOrNull { it.kind == ThreadFeedItemKind.USER_INPUT_REQUEST }
        assertNotNull("the thread has a line for it", activity)
        assertTrue(SettingsToolCallVisibility.entries.all { ThreadToolCallVisibility.shows(activity!!, it) })
        val screen = Beta25TestScreen {
            GoatNativeTheme { ThreadWorkActivityRow(activity!!, ThreadWorkGlyph.entries.first(), expanded = false, live = false, copied = false, onTap = null, onLongPress = {}) }
        }
        try {
            screen.settle()
            assertTrue("${screen.texts()}", line in screen.texts())
            assertTrue("${screen.spoken()}", line in screen.spoken())
        } finally { screen.close() }
    }

    private fun threadSays(word: String, outcome: String, text: String? = null) {
        asks(question("track", options("Beta" to "b")))
        val resolution = line(4, "request.resolved").put("requestId", "ask").put("outcome", outcome).putOpt("text", text)
        val client = client()
        bridge.emitInboundFrame("env-1", "sock-1", JSONObject().put("type", "thread_event_batch").put("threadId", "thr-1").put("lines", JSONArray().put(resolution)).toString())
        repeat(20) { ShadowLooper.idleMainLooper() }
        client.assertLine("$word · Which?")
        page.put(resolution)
        ThreadLogFactsStore.clearAllForTests()
        client(open = 0).assertLine("$word · Which?")
    }

    @Test fun theThreadSaysExpired() = threadSays("Expired", "expired")
    @Test fun theThreadSaysWithdrawn() = threadSays("Withdrawn", "withdrawn")
    @Test fun theThreadSaysDismissed() = threadSays("Dismissed", "cancel")
    @Test fun theThreadSaysDeclined() = threadSays("Declined", "decline")
    @Test fun theThreadSaysClosedWhenTheRunEnded() = threadSays("Question closed", "cancel", "the run ended")
    @Test fun theThreadSaysClosedForAnUnknownOutcome() = threadSays("Question closed", "superseded")

    @Test
    fun aQuestionDismissedHereSaysSoAtOnce() {
        asks(question("track", options("Beta" to "b")))
        val client = client()
        assertEquals(CoreActionResult.Accepted, runBlocking { client.dismissInlineAsk(thread, "ask") })
        client.assertLine("Dismissed · Which?")
    }

    @Test
    fun aQuestionThatIsGoneIsNotAnswered() {
        asks(question("track", options("Beta" to "b")))
        val client = client()
        assertTrue(runBlocking { client.submitUserInput(thread, "gone", mapOf("track" to listOf("b"))) } is CoreActionResult.Rejected)
        assertTrue(bridge.sentRpcs.none { it.method == "resolve_request" })
    }

    /** The card fills the area that scrolls. What the computer refused was written below it, out of sight. */
    @Test
    @Config(qualifiers = "en-w411dp-h891dp-xhdpi")
    fun aRefusedAnswerIsSeen() {
        asks(question("track", options("Beta" to "b", "Nightly" to "n", "Production" to "prod", "Canary" to "c", "Edge" to "e")))
        val client = client()
        bridge.rpcResponder = { rpc -> (rpc.method != "resolve_request") to JSONObject().put("code", "invalid_request").put("message", "Not taken").toString() }
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
        val controller = ThreadFeedController(thread, client, scope)
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry(), onUnregisteredRoute = {})
        val screen = Beta25TestScreen {
            GoatNativeTheme {
                CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                    ProvideRichContent(RichContentScope(client, "env-1", "thr-1", "Mac")) {
                        val feed by controller.uiState.collectAsState()
                        ThreadPendingRequestSlot(feed, controller, "env-1", client, onStop = {})
                    }
                }
            }
        }
        try {
            screen.click("Beta")
            screen.click("Submit answers")
            assertTrue(screen.settleUntil { controller.uiState.value.errorMessage != null })
            val message = controller.uiState.value.errorMessage!!
            assertTrue(message, screen.has(message))
            assertTrue("${screen.boundsOf(message)}", screen.boundsOf(message).height > 8f)
        } finally {
            screen.close()
            scope.cancel()
        }
    }

    private fun asksInSummary() {
        page.put(line(3, "request.opened").put("requestId", "ask").put("kind", "question").put("origin", "agent").put("summary", "What should it be called?"))
    }

    /** An agent can ask with a summary and no question. The computer then reads the text, and an older one between them lets the text pass only with "answers". */
    @Test
    fun aSummaryWithoutAQuestionIsAnsweredWithWords() {
        asksInSummary()
        val client = client()
        val sent = sent(mapOf(client.observeThread(thread).value!!.openQuestions().single().questions.single().id to listOf("Canary")), client)
        assertEquals("answered", sent.getString("outcome"))
        assertEquals("Canary", sent.optString("text"))
        assertEquals("""{"ask":"Canary"}""", sent.optJSONObject("answers")?.toString())
    }

    private fun fromNotification(text: String): JSONObject {
        val client = client()
        assertEquals(CoreActionResult.Accepted, runBlocking { client.answerInlineAsk(thread, "ask", text, emptyList()) })
        return JSONObject(bridge.sentRpcs.single { it.method == "resolve_request" }.paramsJson)
    }

    @Test
    fun aSummaryWithoutAQuestionIsAnsweredFromANotification() {
        asksInSummary()
        val sent = fromNotification("Canary")
        assertEquals("Canary", sent.optString("text"))
        assertEquals("""{"ask":"Canary"}""", sent.optJSONObject("answers")?.toString())
    }

    /** The phone cannot tell a decision from a question here, and the computer refuses "answers" on a decision. */
    @Test
    fun aRequestThatIsNotLoadedGetsOnlyTheWords() {
        asks(question("track", options("Beta" to "b")))
        val client = client()
        runBlocking { client.answerInlineAsk(thread, "not-loaded", "Canary", emptyList()) }
        val sent = JSONObject(bridge.sentRpcs.single { it.method == "resolve_request" }.paramsJson)
        assertEquals("Canary", sent.optString("text"))
        assertFalse("$sent", sent.has("answers"))
    }

    @Test
    fun aLabelTypedIntoANotificationIsItsOption() {
        asks(question("track", options("Beta" to "b", "Production" to "prod")))
        assertEquals("prod", fromNotification("production").getJSONObject("answers").get("track"))
    }

    @Test
    fun aLabelOfTwoOptionsStaysAsTyped() {
        asks(question("track", options("Same" to "a", "Same" to "b")))
        assertEquals("Same", fromNotification("Same").getJSONObject("answers").get("track"))
    }

    /** The log has the answer [theirs] of another device before the [reply] to mine, which is "b". */
    private fun answeredElsewhere(theirs: String, reply: () -> Pair<Boolean, String>): Pair<CoreActionResult, String?> {
        asks(question("track", options("Beta" to "b", "Nightly" to "n")))
        val client = client()
        bridge.rpcResponder = { rpc ->
            if (rpc.method != "resolve_request") true to "{}" else {
                val line = line(4, "request.resolved").put("requestId", "ask").put("outcome", "answered").put("answers", JSONObject().put("track", theirs))
                bridge.emitInboundFrame("env-1", "sock-1", JSONObject().put("type", "thread_event_batch").put("threadId", "thr-1").put("lines", JSONArray().put(line)).toString())
                reply()
            }
        }
        val result = runBlocking { client.submitUserInput(thread, "ask", mapOf("track" to listOf("b"))) }
        return result to client.observeThread(thread).value!!.items.first { it.ask != null }.ask!!.selectedAnswer
    }

    @Test
    fun anAnswerFromElsewhereIsNotCoveredByMineWithoutAReply() {
        val (result, shown) = answeredElsewhere("n") { error("no reply") }
        assertEquals("n", shown)
        assertEquals("This question was already answered.", (result as? CoreActionResult.Rejected)?.message)
    }

    @Test
    fun anAnswerFromElsewhereIsNamedWhenMineIsRefused() {
        val (result, shown) = answeredElsewhere("n") { false to JSONObject().put("code", "request_not_found").put("message", "request is not open").toString() }
        assertEquals("n", shown)
        assertEquals("This question was already answered.", (result as? CoreActionResult.Rejected)?.message)
    }

    @Test
    fun theSameAnswerFromElsewhereCountsAsMine() {
        assertEquals(CoreActionResult.Accepted to "b", answeredElsewhere("b") { error("no reply") })
    }

    /** The computer took mine while its log had another one already. What the log says is what counts. */
    @Test
    fun theAnswerInTheLogStaysWhenMineIsTaken() {
        assertEquals("n", answeredElsewhere("n") { true to "{}" }.second)
    }

    /** The id of an item is not the id of a request, and the computer would file the answer nowhere. */
    @Test
    fun nothingIsSentWhileOnlyTheItemIsHere() {
        page.put(line(2, "run.started").put("runId", "run-1").put("inputIds", JSONArray()))
        val item = JSONObject().put("id", "item-1").put("requestId", "codex:3:item-1").put("type", "user_input_request").put("questions", JSONArray().put(question("track", options("Beta" to "b"))))
        page.put(line(3, "item.completed").put("runId", "run-1").put("item", item))
        val client = client()
        val shown = client.observeThread(thread).value!!.openQuestions().single()
        assertTrue(shown.isItemOnly)
        assertTrue(runBlocking { client.submitUserInput(thread, shown.requestId, mapOf("track" to listOf("b"))) } is CoreActionResult.Rejected)
        assertTrue(bridge.sentRpcs.none { it.method == "resolve_request" })
    }

    /** Until the request is here nobody can take an answer. What was chosen meanwhile stays. */
    @Test
    @Config(qualifiers = "en-w411dp-h891dp-xhdpi")
    fun aChoiceMadeBeforeTheRequestCameStays() {
        page.put(line(2, "run.started").put("runId", "run-1").put("inputIds", JSONArray()))
        bridge.rpcResponder = { rpc -> true to if (rpc.method == "read_page") JSONObject().put("lines", page).put("hasMore", false).toString() else "{}" }
        val client = LiveGoatCoreClient(PenChannel.DEV, bridge, ioDispatcher = Dispatchers.Main.immediate)
        fun emit(frame: JSONObject) = bridge.emitInboundFrame("env-1", "sock-1", frame.put("threadId", "thr-1").toString())
        bridge.emitInboundFrame("env-1", "sock-1", JSONObject().put("type", "phone_hello").put("environmentId", "env-1").toString())
        client.observeThread(thread)
        repeat(20) { ShadowLooper.idleMainLooper() }
        val item = JSONObject().put("id", "item-1").put("requestId", "codex:3:item-1").put("type", "user_input_request").put("questions", JSONArray().put(question("track", options("Beta" to "b", "Nightly" to "n"))))
        emit(JSONObject().put("type", "item_started").put("runId", "run-1").put("item", item))
        cardOf(client) { controller ->
            assertTrue("${texts()}", settleUntil { has("Nightly") })
            click("Nightly")
            assertFalse("nothing takes the answer yet", isEnabled("Submit answers"))
            val request = line(5, "request.opened").put("requestId", "req-1").put("itemId", "item-1").put("kind", "question").put("runId", "run-1").put("summary", "Which?")
            emit(JSONObject().put("type", "thread_event_batch").put("lines", JSONArray().put(request)))
            assertTrue("${controller.uiState.value.question}", settleUntil { isEnabled("Submit answers") })
            click("Submit answers")
            val sent = JSONObject(bridge.sentRpcs.single { it.method == "resolve_request" }.paramsJson)
            assertEquals("req-1", sent.getString("requestId"))
            assertEquals("n", sent.getJSONObject("answers").get("track"))
        }
    }

    private fun cardOf(client: LiveGoatCoreClient, verify: Beta25TestScreen.(ThreadFeedController) -> Unit) {
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
        val controller = ThreadFeedController(thread, client, scope)
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry(), onUnregisteredRoute = {})
        val screen = Beta25TestScreen {
            GoatNativeTheme {
                CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                    ProvideRichContent(RichContentScope(client, "env-1", "thr-1", "Mac")) {
                        val feed by controller.uiState.collectAsState()
                        ThreadPendingRequestSlot(feed, controller, "env-1", client, onStop = {})
                    }
                }
            }
        }
        try { screen.verify(controller) } finally { screen.close(); scope.cancel() }
    }
}
