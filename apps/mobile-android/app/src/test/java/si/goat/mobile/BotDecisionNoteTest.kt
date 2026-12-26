package si.goat.mobile

import androidx.compose.runtime.CompositionLocalProvider
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.app.CutoverMigrationState
import si.goat.mobile.core.rpc.CutoverGatedGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.bots.chat.GoatBotChatScreen
import si.goat.mobile.features.bots.chat.GoatBotFullViewModel
import si.goat.mobile.features.bots.chat.GoatBotViewModelHolder
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.LocalGoatNavigator

/** What the computer tells the bot about an answer (goat2-host-ports bot/asks.rs delivery_text), as the person sees it in the bot chat. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [34], qualifiers = "en-w411dp-h891dp-xhdpi", application = android.app.Application::class)
class BotDecisionNoteTest {
    private val bridge = FakeNativeClientBridge()
    private val page = JSONArray()
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private var seq = 0

    @After fun tearDown() = scope.cancel()

    private val CLOSED_WORDS = setOf("Expired", "Withdrawn", "Dismissed", "Declined", "Question closed")

    private fun line(type: String) = JSONObject().put("v", 1).put("seq", ++seq).put("at", "2026-12-22T00:%02d:00Z".format(seq)).put("type", type)
    private fun option(label: String, value: String) = JSONObject().put("label", label).put("description", label).put("value", value)
    private fun question(id: String, text: String, vararg options: JSONObject) =
        JSONObject().put("id", id).put("header", "").put("question", text).put("options", JSONArray(options.toList()))
    private fun asks(vararg questions: JSONObject, summary: String = "Which track?") {
        page.put(
            line("request.opened").put("origin", "agent").put("requestId", "ask_1").put("kind", "question").put("runId", "run-1").put("summary", summary)
                .apply { if (questions.isNotEmpty()) put("questions", JSONArray(questions.toList())) },
        )
    }
    private fun decides() {
        val options = JSONArray().put(JSONObject().put("id", "opt-a").put("label", "Canary").put("consequence", "")).put(JSONObject().put("id", "opt-b").put("label", "Stable").put("consequence", ""))
        page.put(line("request.opened").put("origin", "agent").put("requestId", "ask_1").put("kind", "decision").put("runId", "run-1").put("summary", "Which track?").put("options", options))
    }
    private fun resolved(outcome: String, change: JSONObject.() -> Unit = {}) { page.put(line("request.resolved").put("requestId", "ask_1").put("outcome", outcome).apply(change)) }
    private fun told(text: String) { page.put(line("input.accepted").put("inputId", "in-1").put("mode", "followup").put("from", JSONObject().put("kind", "system")).put("text", text).put("clientRequestId", "answer:ask_1")) }

    private fun answered(answer: String, by: String = "the person") =
        "Decision answered: Which track?\nDecision id: pending:thr-bot:ask_1\nAnswer:" + (if (answer.startsWith("\n")) "" else " ") + answer + "\nAnswered by: " + by
    private val withdrawn = "Decision withdrawn: Which track?\nDecision id: pending:thr-bot:ask_1\nthe person dismissed it without answering. A withdrawn item means no."
    private val expired = "Decision expired: Which track?\nDecision id: pending:thr-bot:ask_1\nNobody answered before it expired. An expired item means no."
    private val track = question("track", "Which track?", option("Nightly", "nightly-0"), option("Production", "prod"))

    private lateinit var viewModel: GoatBotFullViewModel

    /** [older] is the page before the first one. */
    private fun chat(older: JSONArray? = null, verify: Beta25TestScreen.() -> Unit) {
        page.put(line("item.completed").put("runId", "run-9").put("item", JSONObject().put("id", "last").put("type", "assistant_message").put("text", "The end of the chat")))
        val newest = page.getJSONObject(0).getInt("seq")
        bridge.rpcResponder = { rpc ->
            val isOlder = older != null && JSONObject(rpc.paramsJson).optLong("before", Long.MAX_VALUE) <= newest
            true to if (rpc.method == "read_page") JSONObject().put("lines", if (isOlder) older else page).put("hasMore", older != null && !isOlder).toString() else "{}"
        }
        val live = LiveGoatCoreClient(PenChannel.DEV, bridge, ioDispatcher = Dispatchers.Main.immediate)
        val client = CutoverGatedGoatCoreClient(
            penChannel = PenChannel.DEV, cutoverState = MutableStateFlow<CutoverMigrationState>(CutoverMigrationState.NoLegacyData),
            underlyingProvider = { live }, scope = scope, ioDispatcher = Dispatchers.Main.immediate,
        )
        fun emit(frame: JSONObject) = bridge.emitInboundFrame("env-1", "sock-1", frame.toString())
        emit(JSONObject().put("type", "phone_hello").put("environmentId", "env-1"))
        emit(JSONObject().put("type", "bot_changed").put("subId", "cards-1").put("bot", JSONObject().put("botId", "goat").put("role", "main").put("name", "GOAT Bot").put("sessionThreadId", "thr-bot")))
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
        try {
            assertTrue("the chat is here", screen.settleUntil { screen.has("The end of the chat") })
            screen.verify()
        } finally { screen.close() }
    }

    private fun Beta25TestScreen.assertNoEnvelope() {
        val all = texts().joinToString("\n")
        for (part in listOf("Decision ", "pending:", "decision:", "Answered by", "thr-bot", "ask_1", "nightly-0", "- note", "means no")) assertFalse("$part in $all", part in all)
    }
    private fun Beta25TestScreen.assertLine(text: String) = assertEquals("${texts()}", 1, texts().count { it == text })
    private fun Beta25TestScreen.assertNoLine() = assertTrue("${texts()}", texts().none { it.startsWith("Answered") || it == "Question closed" })

    @Test
    fun theCardOfTheQuestionIsEnough() {
        asks(track)
        resolved("answered") { put("answers", JSONObject().put("track", "nightly-0")) }
        told(answered("\n- Which track?: nightly-0"))
        chat { assertNoEnvelope(); assertNoLine(); assertLine("Nightly") }
    }

    @Test
    fun withoutItsQuestionTheAnswerIsOneLine() {
        told(answered("Newest first"))
        chat { assertNoEnvelope(); assertLine("Answered · Newest first") }
    }

    @Test
    fun severalAnswersAreOneLine() {
        told(answered("\n- Layout: Single line\n- Scope: Mobile too"))
        chat { assertNoEnvelope(); assertLine("Answered · Layout: Single line · Scope: Mobile too") }
    }

    /** One question and one colon can only be cut in one place. */
    @Test
    fun theAnswerToOneQuestionStandsAlone() {
        told(answered("\n- Which track?: Nightly"))
        chat { assertNoEnvelope(); assertLine("Answered · Nightly") }
    }

    /** Without the questions nobody knows whether a line is a question or a part of the answer before it. */
    @Test
    fun aListInsideAnAnswerStaysWhole() {
        told(answered("\n- Layout: Single line\n- Notes: first\n- price: 10\nend"))
        chat { assertNoEnvelope(); assertLine("Answered · Layout: Single line · Notes: first · price: 10 · end") }
    }

    @Test
    fun aQuestionWithAColonIsNotCutInHalf() {
        told(answered("\n- Where: all or one?: Everywhere"))
        chat { assertNoEnvelope(); assertLine("Answered · Where: all or one?: Everywhere") }
    }

    /** A newer computer can say more, or say it in another way. The answer is what counts. */
    @Test
    fun aLineTheAppDoesNotKnowDoesNotHideTheAnswer() {
        told(answered("Newest first") + "\nAnswered at: 10:00")
        chat { assertNoEnvelope(); assertLine("Answered · Newest first · Answered at: 10:00") }
    }

    @Test
    fun anotherNameForTheAnswerDoesNotHideIt() {
        told(answered("Newest first").replace("\nAnswer:", "\nReply:"))
        chat { assertNoEnvelope(); assertLine("Answered · Reply: Newest first") }
    }

    @Test
    fun anotherKindOfIdDoesNotHideTheAnswer() {
        told(answered("Newest first").replace("Decision id: pending:", "Decision id: ask:"))
        chat { assertNoEnvelope(); assertLine("Answered · Newest first") }
    }

    /** The line says which thread, and nothing else does. */
    @Test
    fun anIdInANewLineIsNotShown() {
        told(answered("Newest first", by = "agent:thr-parent") + "\nThread: thr-bot\nBy: agent:thr-parent")
        chat { assertNoEnvelope(); assertFalse("${texts()}", texts().any { "thr-parent" in it }); assertLine("Answered · Newest first") }
    }

    @Test
    fun wordsOfAnAgentThatLookLikeTheNoteStay() {
        told(answered("Answered by: the docs team, see page 3", by = "agent:thr-parent"))
        chat { assertLine("Answered · Answered by: the docs team, see page 3"); assertFalse(has("agent:thr-parent")) }
    }

    @Test
    fun aNoteInsideTheAnswerOfAnAgentKeepsItsWords() {
        told(answered("Asked above.\nDecision answered: Ship?\nDecision id: pending:thr-bot:ask_9\nAnswer: Tomorrow\nAnswered by: the person", by = "agent:thr-parent"))
        chat { assertNoEnvelope(); assertLine("Answered · Asked above. · Answer: Tomorrow") }
    }

    /** The computer sent no questions, so only the names say what each answer is for. */
    @Test
    fun namedAnswersKeepTheirNames() {
        asks(summary = "Channel and version?")
        resolved("answered") { put("text", "channel: beta, version: 2\n- note: both are free").put("answers", JSONObject().put("channel", "beta").put("version", "2")) }
        told(answered("channel: beta, version: 2\n- note: both are free", by = "agent:thr-parent"))
        chat { assertNoEnvelope(); assertLine("channel: beta, version: 2"); assertLine("Answered · channel: beta, version: 2 · both are free") }
    }

    /** The card can be on a page that is read later. Then it says all of it, and the line goes. */
    @Test
    fun anOlderPageBringsTheCard() {
        asks(track)
        resolved("answered") { put("answers", JSONObject().put("track", "nightly-0")) }
        val older = JSONArray((0 until page.length()).map(page::getJSONObject))
        while (page.length() > 0) page.remove(0)
        told(answered("\n- Which track?: nightly-0"))
        chat(older) {
            if (!has("Nightly")) viewModel.loadOlderHistory()
            assertTrue("${texts()}", settleUntil { has("Nightly") })
            assertNoEnvelope(); assertNoLine(); assertLine("Nightly")
        }
    }

    @Test
    fun aFormThatShowsItsAnswersIsEnough() {
        asks(track, question("scope", "Where: all?", option("Phone", "p"), option("Everywhere", "all")))
        resolved("answered") { put("answers", JSONObject().put("scope", "all").put("track", "prod")) }
        told(answered("\n- Which track?: prod\n- Where: all?: all"))
        chat { assertNoEnvelope(); assertNoLine(); assertLine("Production, Everywhere") }
    }

    @Test
    fun aClosedQuestionSaysSoOnce() {
        asks(track)
        resolved("cancel")
        told(withdrawn)
        chat { assertNoEnvelope(); assertNoLine(); assertLine("Dismissed") }
    }

    @Test
    fun withoutItsQuestionAWithdrawnOneIsClosed() {
        told(withdrawn)
        chat { assertNoEnvelope(); assertLine("Question closed") }
    }

    @Test
    fun anExpiredQuestionSaysSoOnce() {
        asks(track)
        resolved("expired")
        told(expired)
        chat { assertNoEnvelope(); assertNoLine(); assertLine("Expired") }
    }

    @Test
    fun withoutItsQuestionAnExpiredOneIsClosed() {
        told(expired)
        chat { assertNoEnvelope(); assertLine("Question closed") }
    }

    /** The chat is opened after the question was closed. BotQuestionAnswerTest has the same while it is open. */
    private fun cardSays(word: String, outcome: String, text: String? = null) {
        asks(track)
        resolved(outcome) { putOpt("text", text) }
        chat {
            assertLine(word)
            assertEquals("${texts()}", listOf(word), texts().filter { it in CLOSED_WORDS })
            assertFalse("${texts()}", texts().any { it == text } || has("You answered: $word") || has("Send answer"))
        }
    }

    @Test fun nobodyAnsweredInTime() = cardSays("Expired", "expired")
    @Test fun theAgentTookTheQuestionBack() = cardSays("Withdrawn", "withdrawn")
    @Test fun thePersonDismissedTheQuestion() = cardSays("Dismissed", "cancel")
    @Test fun cancelledIsTheSameAsCancel() = cardSays("Dismissed", "cancelled")
    @Test fun dismissedIsTheSameAsCancel() = cardSays("Dismissed", "dismissed")
    @Test fun thePersonDeclinedTheQuestion() = cardSays("Declined", "decline")
    @Test fun theRunEndedBeforeAnAnswer() = cardSays("Question closed", "cancel", "the run ended")
    @Test fun anOutcomeThisAppDoesNotKnowIsClosed() = cardSays("Question closed", "superseded", "by a newer question")

    @Test
    @Config(qualifiers = "ko-w411dp-h891dp-xhdpi")
    fun theCardSaysItInTheLanguageOfThePhone() {
        asks(track)
        resolved("expired")
        chat { assertLine("만료됨") }
    }

    /** The card has no place for the reason, so the line stays. */
    @Test
    fun theReasonOfAnAgentIsNotLost() {
        asks(track)
        resolved("answered") { put("text", "Both are free").put("answers", JSONObject().put("track", "nightly-0")) }
        told(answered("\n- Which track?: nightly-0\n- note: Both are free", by = "agent:thr-parent"))
        chat { assertNoEnvelope(); assertLine("Answered · Nightly · Both are free"); assertLine("Nightly"); assertFalse(has("agent:thr-parent")) }
    }

    @Test
    fun theReasonForAnAnswerInWordsIsNotLost() {
        asks()
        resolved("answered") { put("text", "Canary\n- note: Both are free").put("answers", JSONObject().put("ask_1", "Canary")) }
        told(answered("Canary\n- note: Both are free", by = "agent:thr-parent"))
        chat { assertNoEnvelope(); assertLine("Answered · Canary · Both are free") }
    }

    @Test
    fun aDecisionShowsTheOptionAndNotTheReason() {
        decides()
        resolved("decided") { put("optionId", "opt-a").put("text", "It is the safer one") }
        told("Decision answered: Which track?\nDecision id: decision:thr-bot:ask_1\nAnswer: Canary\nAnswered by: agent:thr-parent")
        chat { assertNoEnvelope(); assertNoLine(); assertLine("Canary"); assertFalse("${texts()}", has("It is the safer one")) }
    }

    /** Nothing a person wrote is lost, also when it looks like the note itself. */
    @Test
    fun ownWordsThatLookLikeTheNoteStay() {
        told(answered("see Decision id: 7\n- note: keep this\nAnswered by: my boss"))
        chat { assertLine("Answered · see Decision id: 7 · - note: keep this · Answered by: my boss"); assertFalse(has("pending:thr-bot")) }
    }

    @Test
    fun aLongAnswerIsWhole() {
        told(answered("a".repeat(150)))
        chat { assertLine("Answered · " + "a".repeat(150)) }
    }

    @Test
    fun aPersonMayPasteTheNote() {
        val text = answered("Newest first")
        page.put(line("input.accepted").put("inputId", "mine").put("from", JSONObject().put("kind", "user")).put("createdBy", "user").put("creationSource", "mobile").put("text", text))
        chat { assertTrue("${texts()}", texts().any { "Decision id: pending:thr-bot:ask_1" in it }) }
    }

    @Test
    fun theEchoOfTheEngineAddsNothing() {
        told(answered("Newest first"))
        page.put(line("run.started").put("runId", "run-2").put("inputIds", JSONArray().put("in-1")))
        page.put(
            line("item.completed").put("runId", "run-2").put(
                "item",
                JSONObject().put("id", "echo").put("type", "user_message").put("messageId", "in-1").put("createdBy", "user").put("creationSource", "provider").put("text", answered("Newest first")),
            ),
        )
        chat { assertNoEnvelope(); assertLine("Answered · Newest first") }
    }

    @Test
    @Config(qualifiers = "ko-w411dp-h891dp-xhdpi")
    fun theLineIsInTheLanguageOfThePhone() {
        told(answered("Newest first"))
        chat { assertNoEnvelope(); assertLine("답변함 · Newest first") }
    }

    @Test
    @Config(qualifiers = "ko-w411dp-h891dp-xhdpi")
    fun aClosedQuestionIsInTheLanguageOfThePhone() {
        told(expired)
        chat { assertNoEnvelope(); assertLine("질문 종료됨") }
    }
}
