package si.goat.mobile

import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeout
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
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.auth.PairingState
import si.goat.mobile.core.ffi.QuotedMessage
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.LiveGoatCoreClientActions
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.rpc.QuoteForm
import si.goat.mobile.core.rpc.QuoteSendForms
import si.goat.mobile.core.rpc.QuotedReplies
import si.goat.mobile.core.rpc.quoteContext
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.transport.PersistedPairedHost
import si.goat.mobile.features.bots.BotTargetRoute
import si.goat.mobile.features.bots.LiveGoatBotSendAndProactive
import si.goat.mobile.features.bots.OptimisticBotMessage
import si.goat.mobile.features.bots.chat.GoatBotFullFixtures
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.OutboxStatus

/** A quote on its way out: as a field for a computer that reads it, as text for one that does not, and the same on every try. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], instrumentedPackages = ["si.goat.mobile.quotedsend"])
class QuotedReplySendTest {
    private val quote = QuotedMessage("Found it.", "msg-1", authorLabel = "GOAT", authorKind = QuotedMessage.BOT)
    private val files get() = RuntimeEnvironment.getApplication().getSharedPreferences("goat2_quote_forms_v1", 0)

    @Before
    fun setUp() { QuotedReplies.testCore = QuotedReplyCoreStandIn(); files.edit().clear().commit() }

    @After
    fun tearDown() { QuotedReplies.testCore = null; files.edit().clear().commit() }

    /** The app from its start to its end. The outbox and the disk outlive it. */
    private inner class App(val bridge: FakeNativeClientBridge) {
        private val host = PersistedPairedHost("a", "A", "node", "public", "device", emptyList(), emptyList(), ConnectionRouteKind.PEN_RELAY)
        private val workspace = MutableStateFlow(WorkspaceSnapshot(CoreConnectionState.Disconnected, null, "A", 0, emptyList(), emptyList(), emptyList(), emptyList()))
        val runtime = LiveGoatCoreClientRuntime(
            penChannel = PenChannel.DEV, onAlertFrame = null, bridge = bridge, workspaceFlow = workspace,
            pairingFlow = MutableStateFlow(PairingState.Ready), threadFlows = ConcurrentHashMap(), streamingDeltaFlows = ConcurrentHashMap(),
            hostLookup = { host }, allHostsProvider = { listOf(host) }, ioDispatcher = Dispatchers.Unconfined, clockMs = { 1_000L },
        )
        private val actions = LiveGoatCoreClientActions(runtime, bridge, workspace, runtime.threadFlows, { listOf(host) }, { 1_000L }, null)

        init {
            bridge.subscribeWake { _, _ -> runtime.scheduleDrain() }
            runtime.outboxSync.quoteForms.attach(RuntimeEnvironment.getApplication())
        }

        fun connect() { runtime.attachedSockets["a"] = LiveGoatCoreClientRuntime.AttachedSocket("a", "s1", 1) }
        fun says(readsQuotes: Boolean) = runtime.frames.fleetState.handleHostStatusFrame("a", JSONObject().put("type", "host_status").put("quotedReply", readsQuotes))
        suspend fun send(text: String) = withContext(quoteContext(quote)) { actions.sendMessageWithOptions("a::t", text, ComposerSelection(), emptyList()) }
        suspend fun retry() = actions.retryOutboxItem("a::t", bridge.outbox.single().entryId)
        suspend fun sendToBot(text: String, optimistic: MutableList<OptimisticBotMessage> = mutableListOf(), thread: String? = "t") = withContext(quoteContext(quote)) {
            LiveGoatBotSendAndProactive.sendMessage(
                text = text, attachments = emptyList(), route = BotTargetRoute("a", null, false, null, null), profile = null, botKey = "goat",
                rawTid = thread, runtime = runtime, uploadedAttachments = ConcurrentHashMap(), optimisticMessages = optimistic, freshCid = { "crq-bot" },
                buildResult = { GoatBotFullFixtures.snapshot(0L) },
            )
        }
        fun end() = runtime.scope.cancel()
    }

    private val FakeNativeClientBridge.inputs get() = sentRpcs.filter { it.method == "send_input" }.map { JSONObject(it.paramsJson) }

    private fun app(bridge: FakeNativeClientBridge = FakeNativeClientBridge(), accepts: () -> Boolean = { true }, block: suspend (App) -> Unit) = runBlocking {
        bridge.rpcResponder = { accepts() to "{}" }
        val app = App(bridge)
        try { withTimeout(20_000) { block(app) } } finally { app.end() }
    }

    private fun assertField(sent: JSONObject, text: String) {
        assertEquals(text, sent.getString("text"))
        assertEquals("Found it.", sent.getJSONObject("quotedMessage").getString("excerpt"))
        assertEquals("msg-1", sent.getJSONObject("quotedMessage").getString("messageId"))
    }

    private fun assertWritten(sent: JSONObject, text: String) {
        assertEquals("> Found it.\n\n$text", sent.getString("text"))
        assertFalse(sent.has("quotedMessage"))
    }

    @Test
    fun aComputerThatReadsQuotesGetsTheField() = app { app ->
        app.connect(); app.says(true)
        assertEquals(CoreActionResult.Accepted, app.send("Why?"))
        assertField(app.bridge.inputs.single(), "Why?")
    }

    @Test
    fun anOlderComputerGetsTheQuoteAsText() = app { app ->
        app.connect(); app.says(false)
        app.send("Why?")
        assertWritten(app.bridge.inputs.single(), "Why?")
    }

    @Test
    fun theBotChatSendsTheSame() = app { app ->
        app.connect(); app.says(true)
        val rows = mutableListOf<OptimisticBotMessage>()
        app.sendToBot("Why?", rows)
        assertField(app.bridge.inputs.single(), "Why?")
        assertEquals("The row shows the quote before the computer answers with it", quote, rows.single().quote)
    }

    @Test
    fun aBotChatThatHasNoThreadYetStartsWithTheQuoteAsText() = app { app ->
        app.connect(); app.says(true)
        app.sendToBot("Why?", thread = null)
        val start = app.bridge.sentRpcs.single { it.method == "start_thread" }
        assertWritten(JSONObject(start.paramsJson), "Why?")
    }

    @Test
    fun aCommandGoesWithoutTheQuote() = app { app ->
        app.connect(); app.says(true)
        app.send("/goal pause")
        app.sendToBot("/goal pause")
        app.bridge.inputs.forEach { assertEquals("/goal pause", it.getString("text")); assertFalse(it.has("quotedMessage")) }
        assertEquals(2, app.bridge.inputs.size)
    }

    @Test
    fun aRetryKeepsTheTextAlsoAfterTheComputerWasUpdated() {
        var accepts = false
        app(accepts = { accepts }) { app ->
            app.connect(); app.says(false)
            app.send("Why?")
            assertEquals(OutboxStatus.FAILED, app.bridge.outbox.single().status)
            app.says(true)
            accepts = true
            app.retry()
            assertEquals(2, app.bridge.inputs.size)
            app.bridge.inputs.forEach { assertWritten(it, "Why?") }
            assertEquals("One request", 1, app.bridge.sentRpcs.filter { it.method == "send_input" }.map { it.clientRequestId }.distinct().size)
        }
        assertTrue("A delivered message needs no record", files.all.isEmpty())
    }

    @Test
    fun aRetryKeepsTheFormAfterTheAppWasEnded() {
        val bridge = FakeNativeClientBridge()
        app(bridge, accepts = { false }) { app -> app.connect(); app.says(true); app.send("Why?") }
        assertEquals(setOf<Any?>("FIELD"), files.all.values.toSet())
        app(bridge) { app -> app.connect(); app.says(false); app.retry() }
        assertEquals(2, bridge.inputs.size)
        bridge.inputs.forEach { assertField(it, "Why?") }
    }

    @Test
    fun aMessageWrittenOfflineDecidesWhenItIsSent() = app { app ->
        app.send("Why?")
        assertTrue(app.bridge.inputs.isEmpty())
        val row = app.runtime.threadFlows["a::t"]!!.value!!.outbox.single()
        assertEquals("The waiting row has the words and the quote apart", "Why?" to quote, row.text to row.quote)
        app.connect(); app.says(false)
        app.runtime.outboxSync.dispatchReadyOutbox(app.runtime.attachedSockets["a"]!!, null, null)
        assertWritten(app.bridge.inputs.single(), "Why?")
    }

    @Test
    fun nothingLeavesWhileTheComputerHasNotSaid() = runTest {
        var answer: Boolean? = null
        var calls = 0
        val forms = QuoteSendForms({ _, _ -> answer })
        val params = JSONObject().put("text", "Why?").put("quotedMessage", JSONObject().put("excerpt", "one"))
        val waited = forms.send("r", "a", params) { calls++; CoreValueResult.Success("{}") }
        assertTrue((waited as CoreValueResult.Failure).isUnavailable)
        assertEquals(0, calls)
        assertNull("Nothing is decided yet", forms.formOf("r"))
        answer = true
        forms.send("r", "a", params) { calls++; assertTrue(it.has("quotedMessage")); CoreValueResult.Success("{}") }
        assertEquals(1, calls)
    }

    @Test
    fun aFrameTheComputerCouldNotReadChangesTheFormOnce() = runTest {
        val sent = mutableListOf<JSONObject>()
        val forms = QuoteSendForms({ _, _ -> true })
        val params = JSONObject().put("text", "why?").put("quotedMessage", JSONObject().put("excerpt", "one"))
        val result = forms.send("r", "a", params) { sent += it; CoreValueResult.Failure("refused", errorCode = "bad_frame") }
        assertTrue(result is CoreValueResult.Failure)
        assertEquals(listOf(true, false), sent.map { it.has("quotedMessage") })
        assertEquals("> one\n\nwhy?", sent.last().getString("text"))
        assertEquals(QuoteForm.TEXT, forms.formOf("r"))
    }
}
