package si.goat.mobile

import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatDestinationRegistry
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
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
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowLooper
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.threads.ThreadFeedSourceEntry
import si.goat.mobile.features.threads.detail.ThreadFeedSourceResolver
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

    private fun client(): LiveGoatCoreClient {
        bridge.rpcResponder = { rpc -> true to if (rpc.method == "read_page") JSONObject().put("lines", page).put("hasMore", false).toString() else "{}" }
        val client = LiveGoatCoreClient(PenChannel.DEV, bridge, ioDispatcher = Dispatchers.Main.immediate)
        bridge.emitInboundFrame("env-1", "sock-1", JSONObject().put("type", "phone_hello").put("environmentId", "env-1").toString())
        client.observeThread(thread)
        repeat(20) { ShadowLooper.idleMainLooper() }
        assertEquals("the question is loaded", 1, client.observeThread(thread).value?.openQuestions()?.size)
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

    @Test
    fun aRequestClosedByTheComputerIsNoAnswer() {
        asks(question("track", options("Beta" to "b")))
        assertNull(answeredLine(client()) { put("outcome", "cancel").put("text", "the run ended") })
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
}
